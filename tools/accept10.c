// Ring 3, exercise the public C SDK and replace a process with a Rust ELF.
#include "network.h"
#define SELF "/bin/accept10"
#define CHECK(expr) do { if (!(expr)) return __LINE__; } while (0)
#define ROUNDS 16

static int stage(const char *args, int bytes, int batch) {
    return call(SYS_PREPARE, (uintptr_t)args, bytes, 0, 0, batch);
}
static void digits(char *out, int id) {
    for (int i = 9; i >= 0; --i) {
        out[i] = '0' + id % 10;
        id /= 10;
    }
}
static int reader(char mode, const char *target) {
    int id = 0;
    for (int i = 0; i < 10; ++i) id = 10 * id + target[i] - '0';
    char data[32];
    CHECK(id > 1 && rights() == CAP_FILE);
    for (int i = 0; i < 5; ++i) CHECK(dup(i) < 0);
    CHECK(tty(0, 5) == -EACCES && call(SYS_GUI, 1, 0, 0, 0, 0) == -EACCES);
    CHECK(net_socket(UDP4) == -EACCES && group(id, 4) < 0);
    CHECK(wait_any(&(WaitSource){id, WAIT_CHILD}, 1, 0) < 0);
#ifdef SYS_WAIT_CANCEL
    CHECK(wait_cancel(id) == -ECHILD);
#endif
    CHECK(open("/qa-a", O_WRITE | O_TRUNC) == -EACCES);
    CHECK(open("/qa-ab", O_READ) == -EACCES && open("qa-ab", O_READ) == -EACCES);
    CHECK(list("/", 0, data, sizeof data) == -EACCES);
    CHECK(unlink("/qa-a") == -EACCES && rename("/qa-ab", "/qa-a") == -EACCES);
    CHECK(call(SYS_REDIRECT, 0, 0, (uintptr_t)"/qa-ab", 6, O_READ) == -EACCES);
    int fd = open("/qa-a", O_READ);
    CHECK(fd >= 0 && read(fd, data, sizeof data) == 5 && data[0] == 'a' && data[4] == 'a');
    CHECK(write(fd, "X", 1) < 0 && close(fd) == 0);
    if (mode == 'd') {
        char child[] = SELF "\0c0000000000";
        digits(child + sizeof child - 11, id);
        int p = spawn(child, sizeof child);
        CHECK(p > 0 && wait(p) == 73);
        p = stage(child, sizeof child, 0);
        CHECK(p > 0 && group(p, 2) == 0 && wait(p) == 73);
    }
    char rust[] = "/bin/check10\0" "0000000000";
    digits(rust + sizeof rust - 11, id);
    exec(rust, sizeof rust);
    return __LINE__;
}

static int authority(void) {
    const char guard[] = SELF "\0g";
    int id = stage(guard, sizeof guard, 0);
    CHECK(id > 1);
    int sock = net_socket(UDP4);
    CHECK(sock == 3 && dup(sock) == 4);
    CHECK(call(SYS_REDIRECT, 0, 0, 0, 0, sock) == 0);
    char args[] = SELF "\0d0000000000";
    digits(args + sizeof args - 11, id);
    int p = spawn_limited(args, sizeof args, CAP_FILE, "/qa-a");
    CHECK(p > 0);
    int result = wait(p);
    if (result != 73) {
        print("restricted exit="); number(result); print("\n");
        return __LINE__;
    }
    CHECK(group(id, 2) == 0 && wait(id) == 42);
    CHECK(close(sock) == 0 && close(4) == 0 && close(0) == 0);
    print("PASS document SPAWN PREPARE EXEC Rust and independent guard\n");
    return 0;
}

#if defined(CAP_NOEXEC) && defined(SYS_WAIT_CANCEL)
static int holder(void) {
    const char av[] = SELF "\0g";
    CHECK(rights() == (CAP_FILE | CAP_NOEXEC));
    CHECK(spawn(av, sizeof av) == -EACCES && stage(av, sizeof av, 0) == -EACCES);
    CHECK(exec(av, sizeof av) == -EACCES);
    CHECK(wait_any(NULL, 0, time_ms() + 3000) == -EINTR);
    char data[8];
    int fd = open("/qa-a", O_READ);
    CHECK(fd >= 0 && read(fd, data, sizeof data) == 5 && data[0] == 'a' && data[4] == 'a');
    CHECK(close(fd) == 0);
    return 83;
}

static int lease(void) {
    const char av[] = SELF "\0h";
    int p = spawn_limited(av, sizeof av, CAP_FILE | CAP_NOEXEC, "/qa-a");
    CHECK(p > 0);
    // Holder has never opened the file. The grant itself must pin it.
    CHECK(unlink("/qa-a") == -EBUSY);
    CHECK(rename("/qa-a", "/moved") == -EBUSY);
    CHECK(rename("/qa-ab", "/qa-a") == -EBUSY);
    CHECK(open("/qa-a", O_WRITE | O_TRUNC) == -EBUSY);
    int64_t end = time_ms() + 1500;
    int r;
    while ((r = wait_cancel(p)) == -EAGAIN && time_ms() < end) sleep_ms(10);
    CHECK(r == 0 && wait(p) == 83);
    CHECK(rename("/qa-a", "/moved") == 0 && rename("/moved", "/qa-a") == 0);
    print("PASS grant pin before open, release on exit, NOEXEC\n");
    return 0;
}
#endif

static int series(void) {
    uint64_t before[16], after[16];
    CHECK(info(0, 0, before) == 128);
    int64_t end = time_ms() + 400;
    CHECK(wait_any(NULL, 0, end) == 0 && time_ms() >= end);
    CHECK(info(0, 0, after) == 128);
    print("idle ticks="); number(after[10] - before[10]); print("/");
    number(after[8] - before[8]); print("\n");
    CHECK(after[10] > before[10]);
    int first_fd = -1, joint = 0, bytes = 0, exits = 0, eof = 0;
    for (int i = 0; i < ROUNDS; ++i) {
        const char a[] = SELF "\0a", b[] = SELF "\0b";
        int p = stage(a, sizeof a, 0), q = stage(b, sizeof b, p);
        CHECK(p > 0 && q > 0);
        int f = call(SYS_CONNECT, 0, p, 0, 0, 0);
        int g = call(SYS_CONNECT, 0, q, 0, 0, 0);
        CHECK(f >= 0 && g >= 0 && f != g && (i == 0 || f == first_fd));
        first_fd = f;
        WaitSource src[] = {{f, WAIT_READ}, {g, WAIT_READ}, {p, WAIT_CHILD}, {q, WAIT_CHILD}};
        CHECK(wait_any(src, 4, 0) == 0); // recycled descriptors: no prior EOF
        end = time_ms() + 20;
        CHECK(wait_any(src, 4, end) == 0 && time_ms() >= end);
        CHECK(group(p, 2) == 0);
        end = time_ms() + 2000;
        int mask = wait_any(src, 4, end);
        CHECK(mask > 0 && !(mask & ~15));
        if (mask & (mask - 1)) ++joint;
        CHECK(wait_any(src + 2, 1, end) == 1 && wait_any(src + 3, 1, end) == 1);
        CHECK(wait_any(src, 4, 0) == 15); // level-triggered, no lost child statuses
        CHECK(wait(p) == 31 && wait(q) == 32);
        exits += 2;
        for (int j = 0; j < 2; ++j) {
            char buf[8];
            int fd = src[j].fd;
            CHECK(read(fd, buf, sizeof buf) == 1 && buf[0] == 'a' + j);
            ++bytes;
            CHECK(wait_any(src + j, 1, 0) == 1 && read(fd, buf, sizeof buf) == 0);
            ++eof;
            CHECK(close(fd) == 0 && wait_any(src + j, 1, 0) == -EBADF);
        }
    }
    print("timeouts="); number(ROUNDS); print(" bytes="); number(bytes);
    print(" exits="); number(exits); print(" eof="); number(eof);
    print(" multi-bit first wake="); number(joint); print("\n");
    CHECK(bytes == ROUNDS * 2 && exits == bytes && eof == bytes);
    for (int i = 0; i < 8; ++i) {
        const char blocked[] = SELF "\0w";
        int p = stage(blocked, sizeof blocked, 0);
        CHECK(p > 0 && group(p, 2) == 0);
        WaitSource child = {p, WAIT_CHILD};
        CHECK(wait_any(&child, 1, time_ms() + 30) == 0);
#ifdef SYS_WAIT_CANCEL
        end = time_ms() + 1000;
        int r;
        while ((r = wait_cancel(p)) == -EAGAIN && time_ms() < end) sleep_ms(10);
        CHECK(r == 0 && wait_any(&child, 1, time_ms() + 1000) == 1 && wait(p) == 81);
#else
        CHECK(group(p, 5) == 0 && wait(p) == 130);
#endif
    }
    CHECK(info(0, 0, after) == 128);
    CHECK(after[6] == before[6] && after[7] == before[7] && after[11] == before[11]);
#ifdef SYS_WAIT_CANCEL
    print("PASS 8 cancellations EINTR\n");
#else
    print("PASS 8 signal interruptions (legacy)\n");
#endif
    return 0;
}

int app_main(int argc, char **argv, char **envp) {
    (void)envp;
    if (argc > 1) {
        char mode = argv[1][0];
#if defined(CAP_NOEXEC) && defined(SYS_WAIT_CANCEL)
        if (mode == 'h') return holder();
#endif
        if (mode == 'g') return 42;
        if (mode == 'w') return wait_any(NULL, 0, UINT64_MAX) == -EINTR ? 81 : 82;
        if (mode == 'a' || mode == 'b')
            return write(1, &mode, 1) == 1 ? 31 + mode - 'a' : 1;
        return reader(mode, argv[1] + 1);
    }
    int r = authority();
#if defined(CAP_NOEXEC) && defined(SYS_WAIT_CANCEL)
    if (!r) r = lease();
#endif
    if (!r) r = series();
    if (r) {
        print("FAIL accept10 line "); number(r); print("\n");
        return 1;
    }
    print("PASS acceptance 1+2\n");
    return 0;
}
