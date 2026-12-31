// Independent desktop clients, selected by their executable names.
#include "desktop/gui.h"

static int populate(void) {
    for (int i = 0; i < 512; i++) {
        char path[] = "/load000";
        path[5] += i / 100;
        path[6] += i / 10 % 10;
        path[7] += i % 10;
        int fd = open(path, O_CREATE | O_EXCL | O_WRITE);
        if (fd < 0 || close(fd) < 0)
            return fail("populate failed\n");
    }
    return 0;
}

int app_main(int argc, char **argv, char **env) {
    (void)env;
    if (argc != 1 || title(argv[0]) < 0)
        return 1;
    int reader = argv[0][5] == 'r', crash = argv[0][5] == 'd';
    int timed = argv[0][5] == 't';
    if (timed && gui(60, 0, 0, 0, 1) < 0)
        return fail("trace unavailable\n");
    if (reader && populate())
        return 1;
    int offset = 0, passes = 0;
    for (;;) {
        Event e = {0};
        if (gui(21, 0, &e, 0, reader ? (uint64_t)time_ms() + 1 : UINT64_MAX) < 0)
            return 1;
        if (e.t == CLOSE)
            return 0;
        if (e.t == SIZE && !surface(e.a, e.b))
            return 1;
        if (!W)
            continue;
        if (reader) {
            static uint64_t page[42][9];
            int n = gui(27, offset, "/", 1, (uintptr_t)page);
            if (n < 512)
                return fail("short directory\n");
            offset += 42;
            if (offset >= n) {
                offset = 0;
                if (++passes == 1)
                    print("scan ready\n");
                else if (passes % 2 == 0)
                    print("scan pass\n");
            }
        }
        if (e.t == KEY && crash && e.b == 'x')
            __asm__ volatile("ud2");
        if (e.t != SIZE && e.t != KEY && !reader)
            continue;
        // A slow response must not be credited to a faster reader redraw.
        if (e.t == KEY && e.b == 'z')
            sleep_ms(timed ? 350 : 150);
        fill(0, 0, W, H, reader ? 0x112200 + offset : 0x332200 + e.b * 256);
        if (timed && e.t == KEY) {
            Event r = {0, 0, W, H, W, H, e.g, 0};
            if (!e.g || gui(22, 0, &r, 0, (uintptr_t)canvas) < 0)
                return fail("tagged publish failed\n");
            continue;
        }
        if (timed && e.t == SIZE)
            print("timed ready\n");
        if (publish(0, 0, W, reader && e.t != SIZE ? 8 : H) < 0)
            return fail("publish failed\n");
        if (e.t == KEY && !reader && !crash) {
            char ack[] = "published ?\n";
            ack[10] = e.b;
            print(ack);
        }
    }
}
