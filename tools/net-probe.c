// Guest side of test-link.sh. The isolated peer waits for the UDP marker.
#include "network.h"
#define CHECK(c)                                                                                   \
    do {                                                                                           \
        if (!(c)) {                                                                                \
            print("probe failed line ");                                                           \
            number(__LINE__);                                                                      \
            print("\n");                                                                           \
            return 1;                                                                              \
        }                                                                                          \
    } while (0)
int app_main(int argc, char **argv, char **env) {
    (void)argv;
    (void)env;
    const uint32_t guest = 0x0a070002, host = 0x0a070001;
    int l = net_socket(TCP4);
    CHECK(l >= 3 && net_bind(l, guest, 8080) == 8080 && net_listen(l) == 0);
    CHECK(net_accept(l) == -EAGAIN);
    CHECK(net_wait(l, READABLE, time_ms() + 100) == -ETIMEDOUT);
    int d = net_socket(UDP4);
    CHECK(d >= 3 && net_bind(d, 0, 5000) == 5000 && net_connect(d, host, 7000) == 0);
    CHECK(write(d, "ready", 5) == 5);
    static char b[12288];
    CHECK(net_io(d, b, sizeof b, 0, time_ms() + 4000) == 3 && b[0] == 'o');
    CHECK(net_io(d, b, sizeof b, 0, time_ms() + 4000) == 3 && b[0] == 't');
    close(d);
    CHECK(net_wait(l, READABLE, time_ms() + 5000) == 1);
    // Force several extensions around a live connection. Accept with
    // a high descriptor, then drain the low slots while retaining its dup.
    int fds[260];
    for (int i = 0; i < 260; i++) {
        fds[i] = net_socket(i % 2 ? UDP4 : TCP4);
        CHECK(fds[i] >= 3);
    }
    if (argc > 1) {
        int next = fds[259] + 1, fd;
        while ((fd = net_socket(TCP4)) >= 0) {
            CHECK(fd == next);
            next++;
        }
        CHECK(fd == -ENOMEM);
        // A failed accept must not consume the pending stream or its data.
        CHECK(net_accept(l) == -ENOMEM);
        CHECK(net_wait(l, READABLE, 0) == READABLE);
        while (next > fds[259] + 1)
            CHECK(close(--next) == 0);
    }
    int c = net_accept(l);
    CHECK(c > 260 && net_peer(c) == ((int64_t)6000 << 32 | host));
    int copy = dup(c);
    CHECK(copy > 260);
    close(c);
    for (int i = 0; i < 260; i++)
        CHECK(close(fds[i]) == 0);
    CHECK(net_peer(copy) == ((int64_t)6000 << 32 | host));
    CHECK(dup(l) == 4);
    CHECK(close(4) == 0);
    sleep_ms(150);
    for (int i = 0; i < 6; i++)
        CHECK(net_io(copy, b, 1, 0, time_ms() + 2000) == 1 && b[0] == "abcdef"[i]);
    CHECK(net_io(copy, b, 1, 0, time_ms() + 2000) == 0);
    CHECK(net_io(copy, "ack", 3, 1, time_ms() + 2000) == 3);
    CHECK(net_shutdown(copy) == 0);
    close(copy);
    CHECK(net_wait(l, READABLE, time_ms() + 8000) == 1);
    c = net_accept(l);
    CHECK(c >= 3);
    // The test peer withholds ACKs to fill the send window, then resets.
    CHECK(write(c, b, sizeof b) == 8192);
    CHECK(write(c, b, sizeof b) == 8192);
    CHECK(write(c, b, sizeof b) == -EAGAIN);
    CHECK(net_wait(c, WRITABLE, 0) == -EAGAIN);
    CHECK(net_wait(c, READABLE, time_ms() + 5000) == -ECONNRESET);
    close(c);
    close(l);
    sleep_ms(2300);
    NetInfo m;
    CHECK(net_info(&m) == 0 && !m.limit && !m.active);
    print("PASS guest socket ABI\n");
    return 0;
}
