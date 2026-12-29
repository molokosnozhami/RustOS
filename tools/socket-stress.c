// No fd list: this fresh process starts with exactly descriptors 0..2.
#include "network.h"
#define CHECK(c)                                                                                   \
    do {                                                                                           \
        if (!(c)) {                                                                                \
            print("failed line ");                                                                 \
            number(__LINE__);                                                                      \
            print("\n");                                                                           \
            return 1;                                                                              \
        }                                                                                          \
    } while (0)
// Open all connections before sending the first request. The server
// replies with a known UTF-8 body, then closes each connection.
static int connected(const char *arg) {
    int port = 0;
    for (; *arg; arg++) {
        CHECK(*arg >= '0' && *arg <= '9');
        port = 10 * port + *arg - '0';
        CHECK(port <= 65535);
    }
    enum { CLIENTS = 48 };
    int fds[CLIENTS];
    for (int i = 0; i < CLIENTS; i++) {
        int fd = fds[i] = net_socket(TCP4);
        CHECK(fd >= 3 && net_connect(fd, 0x0a000202, port) == 0);
        CHECK(net_wait(fd, WRITABLE, time_ms() + 4000) == WRITABLE);
    }
    NetInfo m;
    CHECK(net_info(&m) == 0 && m.active == CLIENTS);
    char query[] = "GET /hello HTTP/1.1\r\nHost: demo.test\r\nConnection: close\r\n\r\n";
    for (int i = 0; i < CLIENTS; i++) {
        CHECK(net_io(fds[i], query, sizeof query - 1, 1, time_ms() + 3000) == sizeof query - 1);
    }
    const char expected[] = "Привет из RustOS!\n";
    for (int i = 0; i < CLIENTS; i++) {
        char reply[512];
        int off = 0, n;
        do {
            CHECK(off < (int)sizeof reply);
            n = net_io(fds[i], reply + off, sizeof reply - off, 0, time_ms() + 4000);
            CHECK(n >= 0);
            off += n;
        } while (n);
        int size = sizeof expected - 1;
        CHECK(off >= size);
        for (int j = 0; j < size; j++)
            CHECK(reply[off - size + j] == expected[j]);
        CHECK(close(fds[i]) == 0);
    }
    print("PASS 48 connected TCP clients and replies\n");
    return 0;
}
int app_main(int argc, char **argv, char **env) {
    (void)env;
    if (argc == 3 && argv[1][0] == 'c')
        return connected(argv[2]);
    int hold = argc > 1 && argv[1][0] == 'h';
    int kind = argc > 1 && argv[1][0] == 'u' ? UDP4 : TCP4;
    NetInfo before, m;
    CHECK(net_info(&before) == 0 && before.present && before.limit == 0);
    int n = 0, r;
    while ((r = net_socket(kind)) >= 0) {
        CHECK(r == 3 + n);
        n++;
        if (hold && n == 160) {
            print("holding 160\n");
            sleep_ms(90000);
            return 0;
        }
    }
    print(kind == TCP4 ? "TCP " : "UDP ");
    number(n);
    print(" sockets; errno=");
    number(-r);
    CHECK(net_info(&m) == 0);
    print(" network KiB=");
    number(m.bytes / 1024);
    print("\n");
    CHECK(r == -ENOMEM && n > 160 && m.active == before.active + n && m.refused > before.refused);
    CHECK(net_socket(kind) == -ENOMEM);
    // Keep the highest ID, leaving holes in every extension block below.
    int last = n + 2;
    for (int fd = 3; fd < last; fd++)
        CHECK(close(fd) == 0);
    CHECK(net_info(&m) == 0 && m.active == before.active + 1 && m.bytes <= before.bytes + 65536);
    CHECK(net_bind(last, 0, 32000) == 32000);
    CHECK(dup(last) == 3);
    CHECK(close(last) == 0);
    CHECK(net_local(3) >> 32 == 32000);
    CHECK(net_socket(kind) == 4);
    CHECK(net_bind(4, 0, 32000) == -EADDRINUSE);
    CHECK(close(3) == 0);
    CHECK(net_bind(4, 0, 32000) == 32000);
    CHECK(close(4) == 0);
    CHECK(net_info(&m) == 0 && m.active == before.active && m.bytes == before.bytes);
    print("PASS exhaustion, sparse close, reuse\n");
    return 0;
}
