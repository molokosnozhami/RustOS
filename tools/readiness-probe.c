// The host supplies PEER_PORT for a loopback-only TCP listener.
#include "desktop/gui.h"
#include "network.h"

#define CHECK(expr) do { if (!(expr)) { print("readiness failed: " #expr "\n"); return 1; } } while (0)

// A correct mask only at deadline would hide a missed wake-up.
static int woke(WaitSource *sources, int count, int mask) {
    int64_t end = time_ms() + 5000;
    return wait_any(sources, count, end) == mask && time_ms() < end;
}

int app_main(int argc, char **argv, char **env) {
    (void)argc;
    (void)argv;
    (void)env;
    CHECK(title("Wait test") == 0);
    int fd = net_socket(TCP4);
    CHECK(fd >= 3 && net_connect(fd, 0x0a000202, PEER_PORT) == 0);
    WaitSource sources[] = {{0, WAIT_GUI}, {fd, WAIT_READ}, {fd, WAIT_WRITE}};
    CHECK(woke(sources + 2, 1, 1));

    // Drain the initial size/focus notifications until a quiet interval.
    Event e;
    int64_t limit = time_ms() + 5000;
    for (;;) {
        int64_t until = time_ms() + 120;
        CHECK(until < limit);
        int ready = wait_any(sources, 2, until);
        if (!ready) {
            CHECK(time_ms() >= until);
            break;
        }
        CHECK(ready == 1 && gui(21, 0, &e, 0, 0) == 0);
        if (e.t == SIZE)
            CHECK(surface(e.a, e.b) && publish(0, 0, W, H) == 0);
    }
    CHECK(W && wait_any(sources, 3, 0) == 4);
    print("ready for x\n");
    CHECK(woke(sources, 2, 1));
    CHECK(wait_any(sources, 3, 0) == 5);
    CHECK(gui(21, 0, &e, 0, 0) == 0 && e.t == KEY && e.b == 'x');
    CHECK(woke(sources, 2, 1));
    CHECK(gui(21, 0, &e, 0, 0) == 0 && e.t == UPKEY);
    CHECK(write(fd, "?", 1) == 1);
    CHECK(woke(sources, 2, 2));
    CHECK(wait_any(sources, 3, 0) == 6);
    // Keep the byte unread while a second key arrives.
    print("ready for y\n");
    CHECK(woke(sources, 1, 1));
    CHECK(wait_any(sources, 3, 0) == 7);
    char c;
    CHECK(read(fd, &c, 1) == 1 && c == '!');
    CHECK(wait_any(sources, 2, 0) == 1);
    CHECK(gui(21, 0, &e, 0, 0) == 0 && e.t == KEY && e.b == 'y');
    CHECK(woke(sources, 2, 1));
    CHECK(gui(21, 0, &e, 0, 0) == 0 && e.t == UPKEY);
    CHECK(wait_any(sources, 2, 0) == 0);
    CHECK(write(fd, "+", 1) == 1 && close(fd) == 0);
    print("PASS mixed readiness\n");
    return 0;
}
