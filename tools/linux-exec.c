// Native RustOS test only. The replacement /bin/hello14 is a separate,
// unchanged Linux binary built without the SDK.
#include "common.h"
#define SELF "/bin/exec14"
#define CHECK(e) do { if (!(e)) { print("FAIL exec14 line="); number(__LINE__); print("\n"); return 1; } } while (0)
static const char envp[] = "LC_ALL=C";
static const char launch[] = "/bin/hello14\0exec-ok\0" "37";

static int same_state(const uint64_t *a, const uint64_t *b) {
    // Available KiB, page tables, tasks, open descriptors, unread statuses.
    return a[1] == b[1] && a[3] == b[3] && a[6] == b[6] && a[7] == b[7] && a[11] == b[11];
}

static int replace(void) {
    long original = pid(), fd = open("/guide.txt", O_READ), addr = pages(1);
    CHECK(fd >= 0 && addr > 0 && seek(fd, 3, 0) == 3);
    volatile unsigned char *sentinel = (volatile unsigned char *)addr;
    *sentinel = 42;

    static const struct { const char *path; int error; } bad[] = {
        {"/bin/missing14", ENOENT}, {"/bin/count", ENOEXEC},
        {"/bin/trunc14", ENOEXEC}, {"/bin/dyn14", ELINUX_DYNAMIC}
    };
    uint64_t before[16], after[16], low[16];
    CHECK(info(0, 0, before) >= 0);
    for (unsigned i = 0; i < sizeof bad / sizeof *bad; i++) {
        const char *path = bad[i].path;
        CHECK(exec_linux(path, len(path) + 1, envp, sizeof envp) == -bad[i].error);
        CHECK(pid() == original && seek(fd, 0, 1) == 3 && *sentinel == 42);
    }
    CHECK(exec_linux(launch, sizeof launch, envp, sizeof envp - 1) == -E2BIG);
    CHECK(exec_linux(NULL, 1, envp, sizeof envp) == -EFAULT);
    // 65 strings: the loader must discard an already populated image
    // and its stack, not just reject the request at the outer boundary.
    const char too_many[65] = {0};
    CHECK(exec_linux(launch, sizeof launch, too_many, sizeof too_many) == -E2BIG);
    CHECK(info(0, 0, after) >= 0 && same_state(before, after));

    long held = 0;
    for (long step = 1024; step; step /= 2)
        while (pages(step) >= 0) held += step;
    // Allow some loading to happen, but not a whole image + 16-page stack.
    CHECK(held >= 16 && pages(-16) >= 0);
    held -= 16;
    CHECK(info(0, 0, low) >= 0);
    for (int i = 0; i < 4; i++) {
        CHECK(exec_linux(launch, sizeof launch, envp, sizeof envp) == -ENOMEM);
        CHECK(info(0, 0, after) >= 0 && same_state(low, after));
        CHECK(pid() == original && seek(fd, 0, 1) == 3 && *sentinel == 42);
    }
    CHECK(pages(-held) >= 0);
    CHECK(info(0, 0, after) >= 0 && same_state(before, after));
    CHECK(pages(-1) >= 0 && close(fd) == 0);
    print("exec14 rollback: 7 errors, 4 OOM; free KiB="); number(low[1]); print("\n");
    exec_linux(launch, sizeof launch, envp, sizeof envp);
    return 2; // no native instruction after a successful replacement
}

int app_main(int argc, char **argv, char **env) {
    (void)env;
    if (argc == 2 && eq(argv[1], "replace"))
        return replace();
    if (argc == 2 && eq(argv[1], "denied")) {
        CHECK(exec_linux(launch, sizeof launch, envp, sizeof envp) == -EACCES);
        CHECK(prepare_linux(launch, sizeof launch, envp, sizeof envp, 0, 0) == -EACCES);
        return 0;
    }
    const char denied[] = SELF "\0denied", child[] = SELF "\0replace";
    long p = spawn_limited(denied, sizeof denied, CAP_FILE | CAP_NOEXEC, "/guide.txt");
    CHECK(p > 0 && wait(p) == 0);
    p = prepare_linux(launch, sizeof launch, envp, sizeof envp, 0, 0);
    CHECK(p > 0);
    CHECK(call(SYS_SEED, p, (uintptr_t)envp, sizeof envp, 0, 0) == -EACCES);
    CHECK(group(p, 4) == 0 && wait(p) == 137);
    p = spawn(child, sizeof child);
    CHECK(p > 0 && wait(p) == 37);
    print("PASS exec14: NOEXEC, SEED, rollback, profile switch, status 37\n");
    return 0;
}
