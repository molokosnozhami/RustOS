// QEMU-only fixture; installed into a disposable image, never into /bin in release.
// Simulate an unrelated application's working set, without kernel fault injection.
// /br-arm starts allocating. Keep a margin for the compositor and disk writes.
// /br-release or the deadline frees all frames, even if the driver stops early.
#include "common.h"
int app_main(int argc, char **argv, char **env) {
    (void)env;
    // Optional free-memory target, in KiB. Default: stage 12 browser test.
    int n = argc == 2 ? integer(argv[1]) : 1600;
    if (n < 1024 || argc > 2) return 2;
    uint64_t reserve = n;
    FileInfo f;
    uint64_t deadline = time_ms() + 120000;
    while (stat("/br-arm", &f) < 0 && (uint64_t)time_ms() < deadline)
        sleep_ms(100);
    if ((uint64_t)time_ms() >= deadline) return 1;
    uint64_t m[16];
    while (info(0, 0, m) >= 0 && m[1] > reserve + 100) {
        uint64_t step = (m[1] - reserve) / 4;
        if (step > 512) step = 512;
        if (pages(step) < 0) break;
    }
    deadline = time_ms() + 90000;
    while (stat("/br-release", &f) < 0 && (uint64_t)time_ms() < deadline)
        sleep_ms(100);
    return 0;
}
