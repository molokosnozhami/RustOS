#include "rustos.h"
#define CHECK(expr) do { if (!(expr)) return __LINE__; } while (0)

int app_main(int argc, char **argv, char **envp) {
    (void)envp;
    CHECK(argc == 2);
    if (argv[1][0] == 'c') {
        CHECK(call(SYS_CLOCK_CTL, 1, 0, 0, 0, 0) == -EACCES);
        CHECK(call(SYS_CLOCK_CTL, 2, 0, 0, 0, 0) == -EACCES);
        CHECK(realtime_utc() > 0);
        return 0;
    }
    if (argv[1][0] == 'u') {
        CHECK(realtime_utc() == -EACCES);
        print("PASS untrusted\n");
        return 0;
    }
    long before = realtime_utc();
    CHECK(before > 0);
    const char child[] = "/bin/platform-probe\0child";
    int pid_ = spawn_limited(child, sizeof child, CAP_NET, NULL);
    CHECK(pid_ > 0 && wait(pid_) == 0);
    unsigned char a[257] = {0}, b[257] = {0};
    CHECK(random_bytes(NULL, 0) == 0);
    CHECK(random_bytes(NULL, 32) == -EFAULT);
    CHECK(random_bytes(a, 257) == -EINVAL);
    if (argv[1][0] == 'n') {
        CHECK(random_bytes(a, 256) == -ENODEV);
        for (int i = 0; i < 256; ++i)
            CHECK(a[i] == 0);
        print("PASS entropy refused\n");
        return 0;
    }
    CHECK(random_bytes(a, 256) == 256 && a[256] == 0);
    CHECK(random_bytes(b, 255) == 255 && b[255] == 0);
    int different = 0;
    for (int i = 0; i < 255; ++i)
        different |= a[i] ^ b[i];
    CHECK(different);
    sleep_ms(1100);
    CHECK(realtime_utc() > before);
    print("PASS trusted utc=");
    number(before);
    print("\n");
    return 0;
}
