#include "http.h"
static int config(int n, char **v) {
    NetInfo m;
    const char *op = n > 1 ? v[1] : "status";
    net_info(&m);
    if (eq(op, "static") && n == 5) {
        char *p = v[2];
        while (*p && *p != '/')
            p++;
        if (!*p)
            return fail("net: expected IP/prefix\n");
        *p++ = 0;
        uint32_t ip, g, d;
        char *sep = v[4];
        while (*sep && *sep != ':')
            sep++;
        int port = 0;
        if (*sep) {
            *sep++ = 0;
            port = integer(sep);
            if (port < 1 || port > 65535)
                return fail("net: invalid DNS port\n");
        }
        int prefix = integer(p);
        if (!parse4(v[2], &ip) || !parse4(v[3], &g) || !parse4(v[4], &d) || prefix < 0 ||
            prefix > 32)
            return fail("net: invalid IPv4 settings\n");
        int r = call(SYS_NET, 2, ip, prefix, g, d | ((uint64_t)port << 32));
        if (r == -EINVAL)
            return fail("net: invalid address or gateway outside prefix\n");
        if (r < 0)
            return problem(r);
        net_info(&m);
    } else if (eq(op, "dhcp") && n == 2) {
        int r = call(SYS_NET, 1, 0, 0, 0, 0);
        if (r < 0)
            return problem(r);
        int64_t end = time_ms() + 12000;
        do {
            sleep_ms(100);
            net_info(&m);
            if (!m.link)
                return problem(-ENETDOWN);
        } while (!m.address && time_ms() < end);
        if (!m.address)
            return fail("net: DHCP timeout (still retrying)\n");
    } else if (eq(op, "stats")) {
        print("rx packets=");
        number(m.rx);
        print(" bytes=");
        number(m.rx_bytes);
        print(" tx packets=");
        number(m.tx);
        print(" bytes=");
        number(m.tx_bytes);
        print("\nICMP errors=");
        number(m.icmp_errors);
        print(" last type/code=");
        number(m.last_icmp >> 8);
        print("/");
        number(m.last_icmp & 255);
        print("\nrx drops/errors=");
        number(m.drops);
        print(" tx busy=");
        number(m.full);
        print(" refused=");
        number(m.refused);
        print(" sockets=");
        number(m.active);
        if (m.limit) {
            print("/");
            number(m.limit);
        } else if (m.present)
            print(" (RAM)");
        print(" memory=");
        number(m.bytes / 1024);
        print(" KiB peak=");
        number(m.peak / 1024);
        print(" KiB\n");
        return 0;
    } else if (!eq(op, "status") || n > 2) {
        return fail("net status | stats | dhcp | static 10.0.2.15/24 10.0.2.2 10.0.2.3\n");
    }
    if (!m.present)
        return problem(-ENODEV);
    print("eth0 e1000 8086:100e link ");
    print(m.link ? "up " : "down ");
    for (int i = 0; i < 6; i++) {
        const char *hex = "0123456789abcdef";
        int b = m.mac >> (8 * i) & 255;
        char pair[] = {hex[b >> 4], hex[b & 15], i == 5 ? ' ' : ':', 0};
        print(pair);
    }
    print(m.dhcp ? "DHCP" : "static");
    print("\nIPv4 ");
    show(m.address);
    print("/");
    number(m.prefix);
    print(" gateway ");
    show(m.gateway);
    print(" DNS ");
    show(m.dns);
    if (m.dns >> 32) {
        print(":");
        number(m.dns >> 32);
    }
    if (m.dhcp) {
        print(" lease ");
        number(m.lease);
        print("s");
    }
    print("\n");
    return 0;
}
static int ping(int n, char **v) {
    int count = 4, timeout = 1500, i = 2;
    while (i + 1 < n) {
        if (eq(v[i], "-c"))
            count = integer(v[i + 1]);
        else if (eq(v[i], "-W"))
            timeout = integer(v[i + 1]);
        else
            break;
        i += 2;
    }
    if (i + 1 != n || count < 1 || count > 65535 || timeout < 1 || timeout > 60000)
        return fail("ping [-c COUNT] [-W MS] HOST\n");
    Answer a;
    int result = lookup(v[i], &a);
    if (result < 0)
        return resolve_error(result);
    uint32_t ip = a.a[0];
    int fd = net_socket(ECHO4);
    if (fd < 0)
        return problem(fd);
    int id = net_bind(fd, 0, 0);
    if (id < 0)
        return problem(id);
    int rc = net_connect(fd, ip, 0);
    if (rc < 0)
        return problem(rc);
    int ok = 0;
    for (int k = 1; k <= count; k++) {
        unsigned char buf[1500] = {8};
        put16(buf + 4, id);
        put16(buf + 6, k);
        unsigned sum = 0x800 + id + k;
        while (sum >> 16)
            sum = (sum & 65535) + (sum >> 16);
        put16(buf + 2, ~sum);
        int64_t start = time_ms();
        rc = net_io(fd, buf, 32, 1, start + timeout);
        if (rc < 0)
            return problem(rc);
        do {
            rc = net_io(fd, buf, sizeof buf, 0, start + timeout);
            if (rc == -ETIMEDOUT) {
                err("ping: timeout\n");
                break;
            }
            if (rc < 0)
                return problem(rc);
            if (rc >= 8 && !buf[0] && get16(buf + 4) == id && get16(buf + 6) == k) {
                show(ip);
                print(" seq=");
                number(k);
                print(" time=");
                number(time_ms() - start);
                print(" ms\n");
                ok++;
                break;
            }
        } while (time_ms() < start + timeout);
        if (k < count)
            sleep_ms(250);
    }
    close(fd);
    return !ok;
}
static int fetch_error(int r, int status) {
    switch (-r) {
    case BAD_URL:
        return fail("fetch: invalid URL\n");
    case TLS_UNAVAILABLE:
        return fail("fetch: HTTPS unavailable (TLS, trusted time, entropy and CA store missing)\n");
    case HEADERS:
        return fail("fetch: header limit\n");
    case PROTOCOL:
        return fail("fetch: invalid or unsupported HTTP framing\n");
    case INCOMPLETE:
        return fail("fetch: incomplete response\n");
    case REDIRECTS:
        return fail("fetch: redirect limit\n");
    case HTTP_STATUS: {
        char s[16];
        decimal(s, status);
        err("fetch: HTTP ");
        err(s);
        return fail("\n");
    }
    default:
        return resolve_error(r);
    }
}
static int fetch(int n, char **v) {
    const char *path = 0;
    if (n == 5 && eq(v[2], "-o"))
        path = v[3];
    else if (n != 3)
        return fail("fetch [-o FILE] URL\n");
    Http h;
    h.status = 0;
    int r = http_open(&h, v[n - 1]);
    if (r < 0)
        return fetch_error(r, h.status);
    unsigned char out[8192];
    int used = 0, progress = path && tty(2, 3) > 0 && tty(0, 0) == 1;
    int64_t next = time_ms() + 1000;
    uint64_t total = 0;
    for (;;) {
        const unsigned char *src;
        r = http_read(&h, &src);
        if (r < 0)
            break;
        if (!r) {
            if (path) {
                r = call(SYS_SPOOL, 3, (uintptr_t)out, used, 0, 0);
                if (r >= 0)
                    r = call(SYS_SPOOL, 4, (uintptr_t)path, len(path), 0, 0);
            }
            break;
        }
        total += r;
        if (!path) {
            r = write_all(1, src, r);
            if (r < 0)
                break;
        } else {
            int count = r;
            while (count) {
                int k = 8192 - used;
                if (count < k)
                    k = count;
                for (int i = 0; i < k; i++)
                    out[used + i] = src[i];
                src += k;
                used += k;
                count -= k;
                if (used == 8192) {
                    r = call(SYS_SPOOL, 3, (uintptr_t)out, used, 0, 0);
                    if (r < 0)
                        break;
                    used = 0;
                }
            }
            if (r < 0)
                break;
            if (progress && time_ms() >= next) {
                char s[32];
                decimal(s, total);
                err("fetch: ");
                err(s);
                err(" bytes\n");
                next = time_ms() + 1000;
            }
        }
    }
    http_close(&h);
    if (r < 0) {
        if (path)
            call(SYS_SPOOL, 0, 0, 0, 0, 0);
        if (r == -EPIPE)
            return 141;
        if (r == -ENOSPC || r == -EBUSY || r == -EACCES || r == -ENOENT || r == -EISDIR)
            return report("fetch", r);
        return fetch_error(r, h.status);
    }
    return 0;
}
int app_main(int argc, char **argv, char **env) {
    (void)env;
    if (argc > 1 && eq(argv[1], "fetch"))
        return fetch(argc, argv);
    if (argc > 1 && eq(argv[1], "ping"))
        return ping(argc, argv);
    if (argc > 1 && eq(argv[1], "resolve")) {
        if (argc != 3)
            return fail("resolve NAME\n");
        Answer a;
        int r = lookup(argv[2], &a);
        if (r < 0)
            return resolve_error(r);
        for (int i = 0; i < a.n; i++) {
            show(a.a[i]);
            print("\n");
        }
        return 0;
    }
    return config(argc, argv);
}
