// The same trusted GUI v1 client must lose clipboard authority when hidden.
#include "desktop/gui.h"

int app_main(int argc, char **argv, char **env) {
    (void)argc;
    (void)argv;
    (void)env;
    if (title("Workspace probe") < 0)
        return 1;
    int pressed = 0, released = 0, hidden = 0;
    for (;;) {
        Event e;
        if (gui(21, 0, &e, 0, UINT64_MAX) < 0)
            return 1;
        if (e.t == SIZE) {
            if (!surface(e.a, e.b))
                return 12;
            fill(0, 0, W, H, 0x39788a);
            publish(0, 0, W, H);
        }
        if (e.t == CLOSE)
            return 0;
        if (e.t == FOCUS && e.a) {
            if (gui(23, 0, "q", 1, 0) != 1)
                return fail("probe: missing focus\n");
            print(hidden ? "probe: focus restored\n" : "probe: focused\n");
            hidden = 0;
        }
        if (e.t == BUTTON && (e.c & 1)) {
            pressed = 1;
            print("probe: captured\n");
        }
        if (e.t == BUTTON && !e.c && pressed)
            released = 1;
        if (e.t == FOCUS && !e.a && pressed) {
            char b[16];
            if (!released || gui(23, 0, "x", 1, 0) != -EACCES ||
                gui(24, 0, b, sizeof b, 0) != -EACCES)
                return fail("probe: stale capture or clipboard\n");
            hidden = 1;
            print("probe: released and denied\n");
        }
        if (hidden && (e.t == KEY || e.t == BUTTON || e.t == MOVE))
            return fail("probe: hidden input\n");
    }
}
