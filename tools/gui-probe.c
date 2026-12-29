// Launched twice by a live compositor. No monitor, keyboard or VRAM rights.
#include "rustos.h"
#define CHECK(e)                                                                                   \
    do {                                                                                           \
        if (!(e)) {                                                                                \
            print("GUI probe failed ");                                                            \
            number(__LINE__);                                                                      \
            print("\n");                                                                           \
            return 1;                                                                              \
        }                                                                                          \
    } while (0)
static long g(int op, void *b, int n, uint64_t extra) {
    return call(SYS_GUI, op, 0, (uintptr_t)b, n, extra);
}
int app_main(int argc, char **argv, char **env) {
    (void)argc;
    (void)argv;
    (void)env;
    uint32_t r[8] = {0, 0, 1, 1, 1, 1, 0, 0}, px = 0xffffff;
    CHECK(g(1, 0, 0, 0) == -EACCES);
    CHECK(g(2, r, 32, (uintptr_t)&px) == -EACCES);
    CHECK(g(20, "Draft", 5, 1) == 0);
    CHECK(g(22, r, 32, 1) == -EFAULT);
    r[0] = UINT32_MAX;
    CHECK(g(22, r, 32, (uintptr_t)&px) == -EINVAL);
    r[0] = 0;
    r[4] = 65535;
    CHECK(g(22, r, 32, (uintptr_t)&px) == -E2BIG);
    r[4] = 1;
    CHECK(g(22, r, 32, (uintptr_t)&px) == 0);
    char *p = "/first";
    int i = open(p, O_WRITE | O_EXCL | O_CREATE);
    if (i == -EEXIST) {
        p = "/other";
        i = open(p, O_WRITE | O_EXCL | O_CREATE);
    }
    CHECK(i >= 0);
    close(i);
    CHECK(g(30, p, 6, 0) == 0);
    sleep_ms(200);
    static char page[8192];
    for (int j = 0; j < 8192; j++)
        page[j] = p[1];
    for (int j = 0; j < 28; j++) {
        CHECK(g(32, page, sizeof page, j * 8192) == 8192 * (j + 1));
        sleep_ms(10);
    }
    CHECK(g(34, 0, 0, 0) > 0);
    print("draft spilled\n");
    sleep_ms(500);
    CHECK(g(31, page, sizeof page, 0) == 8192);
    for (int j = 0; j < 8192; j++)
        CHECK(page[j] == p[1]);
    CHECK(g(33, 0, 0, 0) == 0);
    print("PASS GUI private draft\n");
    return 0;
}
