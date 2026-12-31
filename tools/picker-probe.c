// Treat this process as a trusted picker in a disposable guest. It creates
// its own file exclusively. Exercise the request transfer and all releases.
#include "desktop/gui.h"

#define CHECK(x) do { if (!(x)) { print("FAIL picker "); number(__LINE__); print("\n"); return 1; } } while (0)

int app_main(int argc, char **argv, char **env) {
    (void)argc;
    (void)argv;
    (void)env;
    char path[] = "/picker-sample", request[] = ":/picker-sample";
    int fd = open(path, O_CREATE | O_EXCL | O_WRITE);
    CHECK(fd >= 0);
    CHECK(write_all(fd, "test", 4) == 0);
    CHECK(close(fd) == 0);
    CHECK(title("Picker transfer") >= 0);
    Event e;
    do {
        CHECK(gui(21, 0, &e, 0, UINT64_MAX) == 0);
    } while (e.t != FOCUS || !e.a);
    CHECK(gui(52, 0, path, len(path), 0) > 0);
    CHECK(unlink(path) == -EBUSY);
    CHECK(gui(25, 0, ":/wrong", 7, 0) == -EACCES);
    CHECK(gui(53, 0, 0, 0, 0) == 0);
    CHECK(gui(52, 0, path, len(path), 0) > 0);
    CHECK(gui(25, 0, request, len(request), 0) == 0);
    // Holds through picker -> compositor -> viewer. Even release of the
    // old picker slot cannot free the transferred object.
    CHECK(gui(53, 0, 0, 0, 0) == 0);
    CHECK(unlink(path) == -EBUSY);
    do {
        CHECK(gui(21, 0, &e, 0, UINT64_MAX) == 0);
    } while (e.t != FOCUS || e.a);
    CHECK(unlink(path) == -EBUSY);
    print("PASS picker transferred\n");
    do {
        CHECK(gui(21, 0, &e, 0, UINT64_MAX) == 0);
    } while (e.t != FOCUS || !e.a);
    CHECK(unlink(path) == 0);
    print("PASS picker released\n");
    return 0;
}
