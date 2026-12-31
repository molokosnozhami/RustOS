// Ring 3, COM1 or a frame PTY. All successful waits must preserve input.
#include "rustos.h"
#define CHECK(e) do { if (!(e)) return fail("FAIL " #e "\n"); } while (0)
int app_main(int argc, char **argv, char **envp) {
    (void)envp;
    int pty = argc > 1 && argv[1][0] == 'p';
    WaitSource in = {0, WAIT_READ};
    CHECK(tty(0, 2) == 0);
    CHECK(call(SYS_WAIT_ANY, (uintptr_t)&in, 1, 0, WAIT_VERSION + 1, 0) == -EINVAL);
    CHECK(call(SYS_WAIT_ANY, (uintptr_t)&in, 1, 0, WAIT_VERSION, 1) == -EINVAL);
    CHECK(call(SYS_WAIT_ANY, (uintptr_t)&in, 1, 0, 0, 0) == -EINVAL);
    CHECK(call(SYS_WAIT_ANY, 0, 0, 0, 0, 0) == 0);
    CHECK(wait_cancel(pid()) == -ECHILD);
    int alias = dup(0);
    CHECK(alias >= 3);
    WaitSource set[] = {{alias, WAIT_READ}, {0, WAIT_CHILD}, in};
    unsigned char b[256];
    if (!pty) {
        print("WAIT line!");
        // First byte is echoed, but not a complete cooked line.
        CHECK(wait_any(set, 3, time_ms() + 300) == 0);
        print("WAIT rest!");
    }
    CHECK(wait_any(set, 3, time_ms() + 10000) == 5);
    CHECK(wait_any(set, 3, 0) == 5 && read(0, b, 1) == 1 && b[0] == 'a');
    CHECK(wait_any(set, 3, 0) == 5);
    int n = read(alias, b, sizeof b);
    CHECK(n == (pty ? 2 : 138) && b[n - 1] == '\n');
    for (int i = 0; i + 1 < n; i++)
        CHECK(b[i] == 'b');
    CHECK(tty(0, 1) == 0);
    print("WAIT raw!");
    if (!pty) {
        // Leave typeahead untouched for a timer-only wait. Nothing should
        // continuously retry the request merely because stdin is nonempty.
        uint64_t before[16], after[16];
        CHECK(info(0, 0, before) >= 0);
        CHECK(wait_any(NULL, 0, time_ms() + 300) == 0);
        CHECK(info(0, 0, after) >= 0 && after[10] > before[10]);
        print("typeahead idle ticks=");
        number(after[10] - before[10]);
        print("/");
        number(after[8] - before[8]);
        print("\n");
    }
    CHECK(wait_any(set, 3, UINT64_MAX) == 5 && wait_any(set, 3, 0) == 5);
    CHECK(tty(alias, 5) == 'x');
    CHECK(wait_any(set, 3, time_ms() + 5000) == 5 && read(0, b, sizeof b) == 0);
    CHECK(wait_any(set, 3, time_ms() + 5000) == 5 && read(alias, b, 1) == 1 && b[0] == 'y');
    CHECK(close(alias) == 0 && wait_any(set, 3, 0) == -EBADF);
    if (pty) {
        int f = open("/wait-result", O_CREATE | O_WRITE | O_EXCL);
        CHECK(f >= 0 && write(f, "PTY", 3) == 3 && close(f) == 0);
    }
    print("PASS wait v1 cooked raw EOF\n");
    return 0;
}
