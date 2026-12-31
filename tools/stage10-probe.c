// Ring 3, disposable image. Restricted children have no logging descriptors:
// return the failing line to the unrestricted parent, not a generic exit code.
#include "network.h"
#define CHECK(expr) do { if (!(expr)) return __LINE__; } while (0)
#define SELF "/bin/qa10"
#define DOC "/qa-doc"
#define OTHER DOC "2"

static int limited(char mode) {
    char buf[64];
    FileInfo f;
    CHECK(dup(0) < 0 && dup(1) < 0 && dup(2) < 0);
    CHECK(dup(3) < 0 && dup(4) < 0);
    CHECK(net_socket(UDP4) == -EACCES);
    CHECK(tty(0, 0) == -EACCES);
    CHECK(call(SYS_GUI, 23, 0, (uintptr_t)buf, sizeof buf, 0) == -EACCES);
    CHECK(call(SYS_GUI, 0, 0, 0, 0, 0) == -EACCES);
    CHECK(open(OTHER, O_READ) == -EACCES);
    CHECK(open("/./qa-doc2", O_READ) == -EACCES);
    CHECK(open("/bin/../qa-doc2", O_READ) == -EACCES);
    CHECK(stat(OTHER, &f) == -EACCES);
    CHECK(list("/", 0, buf, sizeof buf) == -EACCES);
    CHECK(call(SYS_REDIRECT, 0, 0, (uintptr_t)OTHER, len(OTHER), O_READ) == -EACCES);
    CHECK(unlink(OTHER) == -EACCES);
    CHECK(rename(OTHER, DOC) == -EACCES);
    if (mode == 'b') {
        CHECK(rights() == CAP_DIR);
        CHECK(list("/bin", 0, buf, sizeof buf) > 0);
        CHECK(stat(SELF, &f) == 0);
        CHECK(open("/bin/../qa-doc", O_READ) == -EACCES);
        CHECK(open("/bin2/file", O_READ) == -EACCES);
        const char narrowed[] = SELF "\0f";
        int sub = spawn_limited(narrowed, sizeof narrowed, CAP_FILE, SELF);
        CHECK(sub > 0 && wait(sub) == 0);
        return 0;
    }
    if (mode == 'f') {
        CHECK(rights() == CAP_FILE && stat(SELF, &f) == 0);
        CHECK(stat("/bin/sh", &f) == -EACCES);
        return 0;
    }
    if (mode == 'n') {
        CHECK(rights() == 0 && open(DOC, O_READ) == -EACCES);
        return 0;
    }
    CHECK(rights() == CAP_FILE);
    CHECK(open(DOC, O_WRITE | O_TRUNC) == -EACCES);
    int fd = open(DOC, O_READ);
    CHECK(fd >= 0 && read(fd, buf, 1) == 1 && buf[0] == 'A');
    CHECK(close(fd) == 0);
    if (mode == 'e') return 0;
    const char child[] = SELF "\0e";
    CHECK(spawn_limited(child, sizeof child, CAP_FILE, OTHER) == -EACCES);
    CHECK(spawn_limited(child, sizeof child, CAP_FILE | CAP_WRITE, DOC) == -EACCES);
    CHECK(spawn_limited(child, sizeof child, CAP_NET, NULL) == -EACCES);
    const char empty[] = SELF "\0n";
    int p = spawn_limited(empty, sizeof empty, 0, NULL);
    CHECK(p > 0 && wait(p) == 0);
    p = spawn(child, sizeof child);
    CHECK(p > 0 && wait(p) == 0);
    exec(child, sizeof child);
    return __LINE__;
}

static int events(void) {
    const char writer[] = SELF "\0w";
    int p = call(SYS_PREPARE, (uintptr_t)writer, sizeof writer, 0, 0, 0);
    CHECK(p > 0);
    int fd = call(SYS_CONNECT, 0, p, 0, 0, 0);
    CHECK(fd >= 0);
    WaitSource sources[32];
    for (int i = 0; i < 32; ++i) sources[i] = (WaitSource){fd, WAIT_READ};
    CHECK(wait_any(sources, 32, 0) == 0);
    int64_t end = time_ms() + 40;
    CHECK(wait_any(sources, 32, end) == 0 && time_ms() >= end);
    CHECK(group(p, 2) == 0);
    CHECK(wait_any(sources, 32, time_ms() + 2000) == UINT32_MAX);
    CHECK(wait_any(sources, 1, 0) == 1); // readiness does not consume data
    char c;
    CHECK(read(fd, &c, 1) == 1 && c == '!');
    CHECK(wait(p) == 0);
    CHECK(wait_any(sources, 1, 0) == 1 && read(fd, &c, 1) == 0);
    CHECK(close(fd) == 0 && wait_any(sources, 1, 0) == -EBADF);
    return 0;
}

int app_main(int argc, char **argv, char **envp) {
    (void)envp;
    if (argc > 1) {
        if (argv[1][0] == 'w') return sleep_ms(30) || write(1, "!", 1) != 1;
        return limited(argv[1][0]);
    }
    int fd = open(OTHER, O_READ);
    CHECK(fd == 3 && dup(fd) == 4);
    const char av[] = SELF "\0d";
    int p = spawn_limited(av, sizeof av, CAP_FILE, DOC);
    int result = p > 0 ? (int)wait(p) : -p;
    if (result) {
        print("FAIL restricted status "); number(result); print("\n");
        return 1;
    }
    char c;
    CHECK(read(fd, &c, 1) == 1 && c == 'B' && close(fd) == 0 && close(4) == 0);
    const char dir[] = SELF "\0b";
    CHECK(call(SYS_REDIRECT, 0, 0, (uintptr_t)OTHER, len(OTHER), O_READ) == 0);
    p = spawn_limited(dir, sizeof dir, CAP_DIR, "/bin");
    CHECK(p > 0 && wait(p) == 0);
    CHECK(read(0, &c, 1) == 1 && c == 'B');
    print("PASS restricted descendants\n");
    result = events();
    if (result) {
        print("FAIL event line "); number(result); print("\n");
        return 1;
    }
    print("PASS stage10 readiness\n");
    return 0;
}
