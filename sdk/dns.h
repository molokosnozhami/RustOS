// DNS over connected UDP. No unaligned loads, recursion or heap allocation.
#pragma once
#include "netutil.h"
enum { NX = 200, TRUNCATED, INVALID_DNS, NO_A, NO_DNS, MALFORMED_NAME, DNS_SERVER, DNS_TIMEOUT };
typedef struct {
    uint32_t a[8], ttl;
    int n;
} Answer;
static uint32_t get32(const unsigned char *p) { return ((uint32_t)get16(p) << 16) | get16(p + 2); }
static int lower(int b) { return b >= 'A' && b <= 'Z' ? b + 32 : b; }
static int same(const char *a, const char *b) {
    while (*a && lower(*a) == lower(*b)) {
        a++;
        b++;
    }
    return !*a && !*b;
}
static int dns_label(int b) {
    return (lower(b) >= 'a' && lower(b) <= 'z') || (b >= '0' && b <= '9') || b == '-' || b == '_';
}
static int name_at(const unsigned char *b, int n, int pos, char *dst) {
    int end = 0, len = 0, hops = 0;
    while (pos < n) {
        unsigned x = b[pos++];
        if (!x) {
            dst[len] = 0;
            return end ? end : pos;
        }
        if (x >= 192) {
            if (pos >= n || ++hops > 16)
                return -1;
            int next = ((x & 63) << 8) | b[pos++];
            if (next < 12 || next >= pos - 2)
                return -1;
            if (!end)
                end = pos;
            pos = next;
        } else {
            if (x > 63 || pos + (int)x > n || len + 1 + (int)x > 254)
                return -1;
            if (len)
                dst[len++] = '.';
            while (x--) {
                if (!dns_label(b[pos]))
                    return -1;
                dst[len++] = b[pos++];
            }
        }
    }
    return -1;
}
static int question(unsigned char *q, const char *host, unsigned id) {
    put16(q, id);
    q[2] = 1;
    q[5] = 1;
    int pos = 12;
    while (*host) {
        int start = pos++;
        while (*host && *host != '.') {
            if (!dns_label(*host) || pos - start > 63)
                return -MALFORMED_NAME;
            q[pos++] = *host++;
        }
        if (pos == start + 1)
            return -MALFORMED_NAME;
        q[start] = pos - start - 1;
        if (*host)
            host++;
    }
    q[pos++] = 0;
    put16(q + pos, 1);
    put16(q + pos + 2, 1);
    return pos + 4;
}
// Rescan at most eight times so an A record may precede its CNAME.
static int answers(const unsigned char *b, int n, unsigned id, char *host, Answer *a, int *hops) {
    char label[256], target[256];
    if (n < 12 || get16(b) != id || (b[2] & 0xf8) != 128 || get16(b + 4) != 1)
        return -EAGAIN;
    int q = name_at(b, n, 12, label);
    if (q < 0 || q + 4 > n || !same(label, host) || get32(b + q) != 65537)
        return -EAGAIN;
    if (b[2] & 2)
        return -TRUNCATED;
    if ((b[3] & 15) == 3)
        return -NX;
    if (b[3] & 15)
        return -DNS_SERVER;
    int changed = 0;
    for (;;) {
        int p = q + 4;
        target[0] = 0;
        for (int i = 0; i < get16(b + 6); i++) {
            p = name_at(b, n, p, label);
            if (p < 0 || p + 10 > n)
                return -INVALID_DNS;
            int t = get16(b + p), cls = get16(b + p + 2), size = get16(b + p + 8);
            uint32_t ttl = get32(b + p + 4);
            p += 10;
            if (p + size > n)
                return -INVALID_DNS;
            if (cls == 1 && same(label, host) && (t == 1 || t == 5)) {
                if (ttl < a->ttl)
                    a->ttl = ttl;
                if (t == 1) {
                    if (size != 4)
                        return -INVALID_DNS;
                    if (a->n < 8)
                        a->a[a->n++] = get32(b + p);
                } else if (name_at(b, n, p, target) != p + size || !*target)
                    return -INVALID_DNS;
            }
            p += size;
        }
        if (a->n)
            return *target ? -INVALID_DNS : 0;
        if (!*target)
            return changed ? 1 : -NO_A;
        if (++*hops > 8 || same(host, target))
            return -INVALID_DNS;
        join(host, 256, target, "");
        changed = 1;
    }
}
static int query_dns(char *host, uint64_t server, Answer *a, int *hops) {
    int fd = net_socket(UDP4);
    if (fd < 0)
        return fd;
    int r = net_connect(fd, server, server >> 32 ? server >> 32 : 53);
    unsigned char q[300] = {0}, b[1500];
    unsigned id = (time_ms() ^ pid() * 31139 ^ net_local(fd) >> 32) & 65535;
    int size = question(q, host, id);
    if (size < 0)
        r = size;
    if (r >= 0)
        for (int tries = 0; tries < 3; tries++) {
            int64_t end = time_ms() + 1200;
            r = net_io(fd, q, size, 1, end);
            if (r < 0)
                break;
            do {
                r = net_io(fd, b, sizeof b, 0, end);
                if (r >= 0)
                    r = answers(b, r, id, host, a, hops);
            } while (r == -EAGAIN && time_ms() < end);
            if (r != -ETIMEDOUT && r != -EAGAIN)
                break;
            r = -DNS_TIMEOUT;
        }
    close(fd);
    return r;
}
// Per-client positive cache, keyed by configured server; never outlives TTL.
typedef struct {
    char name[256];
    Answer value;
    int64_t expires;
    uint64_t server;
} Cached;
static int lookup(const char *name, Answer *result) {
    static Cached cache[4];
    static unsigned cursor;
    *result = (Answer){.ttl = UINT32_MAX};
    if (parse4(name, result->a)) {
        result->n = 1;
        return 0;
    }
    size_t n = len(name);
    if (n && name[n - 1] == '.')
        n--;
    if (!n || n > 253)
        return -MALFORMED_NAME;
    NetInfo m;
    net_info(&m);
    if (!m.present)
        return -ENODEV;
    if (!m.link)
        return -ENETDOWN;
    if (!m.address)
        return -ENETUNREACH;
    if (!m.dns)
        return -NO_DNS;
    for (int i = 0; i < 4; i++) {
        Cached *c = cache + i;
        if (c->server == m.dns && c->expires > time_ms() && same(name, c->name)) {
            *result = c->value;
            return 0;
        }
    }
    char host[256];
    for (size_t i = 0; i < n; i++)
        host[i] = name[i];
    host[n] = 0;
    int r, hops = 0;
    do {
        r = query_dns(host, m.dns, result, &hops);
    } while (r == 1);
    if (!r && result->ttl) {
        Cached *c = &cache[cursor++ % 4];
        join(c->name, sizeof c->name, name, "");
        c->server = m.dns;
        c->value = *result;
        c->expires = time_ms() + 1000LL * result->ttl;
    }
    return r;
}
static inline int resolve_error(int r) {
    switch (-r) {
    case NX:
        return fail("DNS: unknown name (NXDOMAIN)\n");
    case TRUNCATED:
        return fail("DNS: truncated reply; DNS over TCP unavailable\n");
    case NO_DNS:
        return fail("DNS: no server configured\n");
    case NO_A:
        return fail("DNS: no A records\n");
    case INVALID_DNS:
        return fail("DNS: malformed response or alias loop\n");
    case MALFORMED_NAME:
        return fail("DNS: invalid name\n");
    case DNS_SERVER:
        return fail("DNS: server error\n");
    case DNS_TIMEOUT:
        return fail("DNS: server timeout\n");
    default:
        return problem(r);
    }
}
