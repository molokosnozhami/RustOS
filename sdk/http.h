// Streaming IPv4 HTTP/1.1 client. No terminal or filesystem dependency.
// http_open follows redirects; http_read pulls validated body fragments.
// The caller owns the session and can cancel it by closing the descriptor.
#pragma once
#include "dns.h"
enum { BAD_URL = 300, TLS_UNAVAILABLE, PROTOCOL, HEADERS, INCOMPLETE, REDIRECTS, HTTP_STATUS };
typedef struct {
    int fd, status, chunked, sized, done, delimiter;
    uint64_t remaining;
    int pos, end;
    unsigned char input[8192];
    char line[2048], authority[264], path[2048], location[2048];
} Http;
static void http_close(Http *h) {
    if (h->fd >= 0)
        close(h->fd);
    h->fd = -1;
}
static int begins(const char *s, const char *prefix) {
    while (*prefix)
        if (lower(*s++) != lower(*prefix++))
            return 0;
    return 1;
}
static int http_url(Http *h, const char *url, int relative) {
    if (!*url || len(url) > 2047)
        return -BAD_URL;
    for (const unsigned char *p = (const unsigned char *)url; *p; p++)
        if (*p <= 32 || *p >= 127 || *p == '\\' || *p == '#')
            return -BAD_URL;
    if (begins(url, "https:"))
        return -TLS_UNAVAILABLE;
    if (begins(url, "http://"))
        url += 7;
    else if (relative && begins(url, "//"))
        url += 2;
    else if (relative) {
        if (*url == '/')
            return join(h->path, sizeof h->path, url, "") ? 0 : -BAD_URL;
        if (contains(url, ':'))
            return -BAD_URL;
        char *cut = h->path + 1;
        for (char *p = h->path; *p && *p != '?'; p++)
            if (*p == '/')
                cut = p + 1;
        *cut = 0;
        return join(h->path, sizeof h->path, h->path, url) ? 0 : -BAD_URL;
    } else
        return -BAD_URL;
    int k = 0;
    while (*url && *url != '/' && *url != '?') {
        if (k >= 263 || (!dns_label(*url) && *url != '.' && *url != ':'))
            return -BAD_URL;
        h->authority[k++] = *url++;
    }
    if (!k)
        return -BAD_URL;
    h->authority[k] = 0;
    return join(h->path, sizeof h->path, *url == '/' ? "" : "/", url) ? 0 : -BAD_URL;
}
static int http_send(int fd, const char *s) {
    int64_t end = time_ms() + 12000;
    size_t n = len(s);
    while (n) {
        int r = net_io(fd, (void *)s, n, 1, end);
        if (r <= 0)
            return r ? r : -EPIPE;
        s += r;
        n -= r;
    }
    return 0;
}
static int request_get(Http *h) {
    char host[264];
    join(host, sizeof host, h->authority, "");
    int port = 80;
    char *p = host;
    while (*p && *p != ':')
        p++;
    if (*p) {
        *p++ = 0;
        port = integer(p);
    }
    if (!host[0] || port < 1 || port > 65535)
        return -BAD_URL;
    Answer a;
    int r = lookup(host, &a);
    if (r < 0)
        return r;
    for (int i = 0; i < a.n; i++) {
        h->fd = net_socket(TCP4);
        if (h->fd < 0)
            return h->fd;
        r = net_connect(h->fd, a.a[i], port);
        if (!r)
            r = net_wait(h->fd, WRITABLE, time_ms() + 10000);
        if (r >= 0)
            break;
        http_close(h);
    }
    if (r < 0)
        return r;
    const char *parts[] = {"GET ",
                           h->path,
                           " HTTP/1.1\r\nHost: ",
                           h->authority,
                           "\r\nUser-Agent: RustOS/1\r\nAccept: */*\r\nAccept-Encoding: "
                           "identity\r\nConnection: close\r\n\r\n",
                           0};
    for (int i = 0; parts[i]; i++)
        if ((r = http_send(h->fd, parts[i])) < 0)
            return r;
    return 0;
}
static int more(Http *h, int64_t until) {
    if (h->pos < h->end)
        return h->end - h->pos;
    h->pos = 0;
    h->end = net_io(h->fd, h->input, sizeof h->input, 0, until);
    return h->end;
}
static int readline_http(Http *h, int *left, int64_t until) {
    int cr = 0, n = 0;
    while (--*left >= 0) {
        int r = more(h, until);
        if (r <= 0)
            return r ? r : -INCOMPLETE;
        int b = h->input[h->pos++];
        if (cr) {
            if (b != '\n')
                return -PROTOCOL;
            h->line[n] = 0;
            return n;
        }
        if (b == '\r') {
            cr = 1;
            continue;
        }
        if ((b < 32 && b != '\t') || b == 127)
            return -PROTOCOL;
        if (n == 2047)
            return -HEADERS;
        h->line[n++] = b;
    }
    return -HEADERS;
}
static int quantity(const char *p, unsigned base, uint64_t *v) {
    *v = 0;
    int digits = 0;
    for (; *p; p++) {
        int b = lower(*p);
        if (base == 16 && b == ';')
            break;
        unsigned d = b >= '0' && b <= '9' ? b - '0' : b >= 'a' && b <= 'f' ? b - 'a' + 10 : 16;
        if (d >= base || *v > (UINT64_MAX - d) / base)
            return -PROTOCOL;
        *v = *v * base + d;
        digits++;
    }
    return digits ? 0 : -PROTOCOL;
}
static int read_headers(Http *h) {
    int budget = 16384;
    int64_t until = time_ms() + 15000;
    h->pos = h->end = 0;
    for (;;) {
        int n = readline_http(h, &budget, until);
        if (n < 0)
            return n;
        char *s = h->line;
        if (n < 12 || (!starts(s, "HTTP/1.1 ") && !starts(s, "HTTP/1.0 ")) ||
            (s[12] && s[12] != ' '))
            return -PROTOCOL;
        s[12] = 0;
        h->status = integer(s + 9);
        if (h->status < 100 || h->status == 101 || h->status > 599)
            return -PROTOCOL;
        h->sized = h->chunked = h->done = h->delimiter = 0;
        h->location[0] = 0;
        while ((n = readline_http(h, &budget, until)) > 0) {
            char *p = s;
            while (*p && *p != ':') {
                if (*p <= 32)
                    return -PROTOCOL;
                p++;
            }
            if (p == s || !*p)
                return -PROTOCOL;
            *p++ = 0;
            while (*p == ' ' || *p == '\t')
                p++;
            char *q = p + len(p);
            while (q > p && (q[-1] == ' ' || q[-1] == '\t'))
                *--q = 0;
            if (same(s, "Content-Length")) {
                if (h->sized || h->chunked || quantity(p, 10, &h->remaining))
                    return -PROTOCOL;
                h->sized = 1;
            } else if (same(s, "Transfer-Encoding")) {
                if (h->chunked || h->sized || !same(p, "chunked"))
                    return -PROTOCOL;
                h->chunked = 1;
            } else if (same(s, "Location")) {
                if (h->location[0])
                    return -PROTOCOL;
                join(h->location, sizeof h->location, p, "");
            }
        }
        if (n < 0)
            return n;
        if (h->status >= 200)
            break;
    }
    if (!h->sized)
        h->remaining = 0;
    if (h->status == 204)
        h->done = 1;
    return 0;
}
static int http_open(Http *h, const char *url) {
    h->fd = -1;
    for (int count = 0; count <= 5; count++) {
        int r = http_url(h, url, count);
        if (r < 0)
            return r;
        if ((r = request_get(h)) < 0 || (r = read_headers(h)) < 0) {
            http_close(h);
            return r;
        }
        int code = h->status;
        if (code >= 200 && code < 300 && code != 206)
            return 0;
        http_close(h);
        if (!(code == 301 || code == 302 || code == 303 || code == 307 || code == 308) ||
            !h->location[0])
            return -HTTP_STATUS;
        url = h->location;
    }
    return -REDIRECTS;
}
static int http_read(Http *h, const unsigned char **bytes) {
    if (h->done)
        return 0;
    int64_t until = time_ms() + 15000;
    if (!h->remaining) {
        if (h->sized)
            return 0;
        if (h->chunked) {
            int left = 8192, r;
            if (h->delimiter) {
                r = readline_http(h, &left, until);
                if (r)
                    return r < 0 ? r : -PROTOCOL;
            }
            r = readline_http(h, &left, until);
            if (r < 0)
                return r;
            if (quantity(h->line, 16, &h->remaining))
                return -PROTOCOL;
            if (!h->remaining) {
                do {
                    r = readline_http(h, &left, until);
                    if (r > 0 && !contains(h->line, ':'))
                        return -PROTOCOL;
                } while (r > 0);
                h->done = 1;
                return r;
            }
            h->delimiter = 1;
        }
    }
    int n = more(h, until);
    if (n < 0)
        return n;
    if (!n) {
        h->done = 1;
        return h->remaining ? -INCOMPLETE : 0;
    }
    if (h->sized || h->chunked) {
        if ((uint64_t)n > h->remaining)
            n = h->remaining;
        h->remaining -= n;
    }
    *bytes = h->input + h->pos;
    h->pos += n;
    return n;
}
