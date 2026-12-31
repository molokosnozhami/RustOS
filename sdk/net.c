#include "download.h"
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
    case TLS_CLOCK: return fail("fetch: no trusted clock\n");
    case TLS_RANDOM: return fail("fetch: no secure randomness\n");
    case TLS_ROOTS: return fail("fetch: no trusted roots\n");
    case TLS_NAME: return fail("fetch: certificate hostname mismatch\n");
    case TLS_DATE: return fail("fetch: certificate expired\n");
    case TLS_CHAIN: return fail("fetch: untrusted certificate chain\n");
    case TLS_PROTOCOL: return fail("fetch: TLS protocol error\n");
    case TLS_DOWNGRADE: return fail("fetch: HTTPS to HTTP downgrade refused\n");
    case TLS_FUTURE: return fail("fetch: certificate not yet valid\n");
    case REDIRECT_LOOP: return fail("fetch: redirect loop\n");
    case BAD_SCHEME: return fail("fetch: forbidden URL scheme\n");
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
static int stream_error(int r) {
    if (-r >= NX && -r <= DNS_TIMEOUT)
        return DL_DNS;
    switch (-r) {
    case ENOMEM: return DL_MEMORY;
    case BAD_URL: return DL_URL;
    case INCOMPLETE: return DL_SHORT;
    case TLS_FUTURE: return DL_FUTURE;
    case REDIRECT_LOOP: return DL_LOOP;
    case BAD_SCHEME: return DL_SCHEME;
    case REDIRECTS: return DL_LIMIT;
    case ETIMEDOUT: return DL_TIMEOUT;
    case TLS_CLOCK: return DL_CLOCK;
    case TLS_RANDOM: return DL_RANDOM;
    case TLS_ROOTS: return DL_ROOTS;
    case TLS_NAME: return DL_NAME;
    case TLS_DATE: return DL_DATE;
    case TLS_CHAIN: return DL_CHAIN;
    case TLS_PROTOCOL: return DL_TLS;
    case TLS_DOWNGRADE: return DL_DOWNGRADE;
    default: return -r >= BAD_URL ? DL_HTTP : DL_NETWORK;
    }
}
static int frame(uint32_t type, const void *data, uint32_t size, uint64_t value) {
    DlFrame f = {type, size, value};
    int r = write_all(1, &f, sizeof f);
    return r < 0 ? r : write_all(1, data, size);
}
static int stream_event(Http *h, const char *address, int hop, int status) {
    int type = status ? DL_FINAL : hop ? DL_REDIRECT : DL_START;
    int r = frame(type, address, len(address) + 1, status);
    if (r < 0 || !status)
        return r;
    r = frame(DL_TYPE, h->mime, len(h->mime) + 1, 0);
    return r < 0 ? r : frame(DL_LENGTH, 0, 0, h->sized ? h->remaining : UINT64_MAX);
}
static int stream_body(const unsigned char *p, int n, uint64_t total) {
    while (n) {
        int k = n > DL_MAX_CHUNK ? DL_MAX_CHUNK : n;
        total += k;
        int r = frame(DL_CHUNK, p, k, total);
        if (r < 0)
            return r;
        p += k;
        n -= k;
    }
    return 0;
}
static void number_err(uint64_t n) {
    char text[24];
    decimal(text, n);
    err(text);
}
static void progress_line(uint64_t total, uint64_t length, uint64_t elapsed,
                          uint64_t connect, int64_t first) {
    err("fetch: ");
    number_err(total);
    err(" bytes");
    if (length != UINT64_MAX) {
        err(" of ");
        number_err(length);
    }
    if (elapsed) {
        err(" ");
        number_err(total * 1000 / elapsed);
        err(" B/s");
    }
    err(" connect=");
    number_err(connect);
    if (first >= 0) {
        err(" ms first=");
        number_err(first);
    }
    err(" ms\n");
}
static int fetch(int n, char **v, int stream) {
    const char *path = 0;
    if (!stream && n == 5 && eq(v[2], "-o"))
        path = v[3];
    else if (n != 3)
        return fail("fetch [-o FILE] URL\n");
    static Http h;
    int64_t start = time_ms(), first = -1;
    int r = http_open_events(&h, v[n - 1], stream ? stream_event : 0);
    if (r < 0)
        return stream ? stream_error(r) : fetch_error(r, h.status);
    uint64_t length = h.sized ? h.remaining : UINT64_MAX;
    Download disk;
    disk.used = 0;
    int progress = path && tty(2, 3) > 0 && tty(0, 0) == 1;
    int64_t next = time_ms() + 1000;
    uint64_t total = 0;
    for (;;) {
        const unsigned char *src;
        r = http_read(&h, &src);
        if (r <= 0)
            break;
        if (first < 0)
            first = time_ms() - start;
        int count = r;
        r = path ? download_push(&disk, src, count)
                 : stream ? stream_body(src, count, total) : write_all(1, src, count);
        if (r < 0)
            break;
        total += count;
        if (progress && time_ms() >= next) {
            progress_line(total, length, time_ms() - start, h.connect_ms, first);
            next = time_ms() + 1000;
        }
    }
    http_close(&h);
    if (!r && path)
        r = download_publish(&disk, path, 1);
    if (r < 0) {
        if (stream)
            return stream_error(r);
        if (path)
            download_discard();
        if (r == -EPIPE)
            return 141;
        if (r == -ENOSPC || r == -EBUSY || r == -EACCES || r == -ENOENT || r == -EISDIR)
            return report("fetch", r);
        return fetch_error(r, h.status);
    }
    if (progress)
        progress_line(total, length, time_ms() - start, h.connect_ms, first);
    return 0;
}
int app_main(int argc, char **argv, char **env) {
    (void)env;
    if (argc > 1 && eq(argv[1], "fetch"))
        return fetch(argc, argv, 0);
    if (argc > 1 && eq(argv[1], "--stream"))
        return fetch(argc, argv, 1);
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
