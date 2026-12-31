// One-second, deterministic ALTERNATING channel/level probe. No asset files.
#include "common.h"
#include "sound.h"

#define CHECK(expr) do { if (!(expr)) { print("FAIL sound line "); number(__LINE__); print("\n"); return 1; } } while (0)
static const WaitSource ready = {0, WAIT_PCM};
static int16_t block[2048][2];

static int test(void) {
    for (unsigned base = 0; base < 48000; base += 2000) {
        for (unsigned i = 0; i < 2000; ++i) {
            unsigned k = base + i;
            int value = k % 96 < 48 ? 6000 : -6000; // 500 Hz
            block[i][0] = k >= 24000 && k < 40800 ? value : k >= 4800 && k < 5280 ? 12000 : 0;
            block[i][1] = k >= 24000 && k < 40800 ? value : k >= 14400 && k < 15360 ? -9000 : 0;
        }
        CHECK(pcm_write(block, 2000) == 2000);
    }
    CHECK(!pcm_drain() && !pcm_pause(0));
    if (wait_any(&ready, 1, time_ms() + 5000) != 1)
        return fail("sound: DMA timeout; check QEMU audio backend or try --sound=wav:test.wav\n");
    PcmStatus s;
    CHECK(!pcm_status(&s));
    print("PCM played="); number(s.played);
    print(" queued="); number(s.queued);
    print(" underruns="); number(s.underruns);
    print(" overflows="); number(s.overflows);
    print(" resets="); number(s.resets); print("\n");
    CHECK(s.played == 48000 && !s.queued && !s.underruns && !s.overflows);
    CHECK(!pcm_close());
    return 0;
}

static int check(void) {
    const char denied[] = "sound\0denied";
    int child = spawn_limited(denied, sizeof denied, CAP_NOEXEC, NULL);
    CHECK(child > 0 && wait(child) == 0);
    const char busy[] = "sound\0busy";
    child = spawn_limited(busy, sizeof busy, CAP_PCM | CAP_NOEXEC, NULL);
    CHECK(child > 0 && wait(child) == 0);
    CHECK(pcm_status(NULL) == -EFAULT && pcm_write(NULL, 1) == -EFAULT);
    CHECK(pcm_pause(2) == -EINVAL && pcm_volume(101) == -EINVAL);
    CHECK(!pcm_volume(40));
    for (int i = 0; i < 32; ++i) CHECK(pcm_write(block, 1024) == 1024);
    CHECK(pcm_write(block, 1) == -EAGAIN);
    CHECK(wait_any(&ready, 1, time_ms() + 30) == 0);
    PcmStatus s;
    CHECK(!pcm_status(&s) && s.overflows == 1 && s.queued == 32768 && !s.played && s.volume == 40);
    CHECK(!pcm_pause(0) && wait_any(&ready, 1, time_ms() + 2000) == 1);
    CHECK(!pcm_pause(1) && !pcm_status(&s) && s.played && s.queued && s.paused);
    uint64_t paused = s.played;
    sleep_ms(50);
    CHECK(!pcm_status(&s) && s.played == paused);
    CHECK(pcm_write(block, 3000) == 2048);
    CHECK(!pcm_drain() && !pcm_pause(0) && pcm_write(block, 1) == -EPIPE);
    CHECK(wait_any(&ready, 1, time_ms() + 3000) == 1);
    CHECK(!pcm_status(&s) && s.played == 34816 && s.underruns == 0);
    CHECK(!pcm_reset() && !pcm_status(&s) && s.resets == 1 && s.paused && !s.played && !s.queued);
    for (int i = 0; i < 2; ++i) {
        CHECK(pcm_write(block, 480) == 480);
        CHECK(!pcm_pause(0));
        sleep_ms(200);
        CHECK(!pcm_status(&s) && s.underruns == (unsigned)i + 1 && !s.queued);
    }
    CHECK(!pcm_close() && !pcm_open() && !pcm_close());
    print("PASS PCM rights busy reset pause resume wrap overflow underrun reopen\n");
    return 0;
}

int app_main(int argc, char **argv, char **envp) {
    (void)envp;
    const char *mode = argc < 2 ? "test" : argv[1];
    if (eq(mode, "denied")) return pcm_open() == -EACCES ? 0 : 1;
    if (eq(mode, "busy")) return pcm_open() == -EBUSY && pcm_close() == -EBADF ? 0 : 1;
    long q = pcm_query();
    if (q == -ENODEV) return fail("sound: no AC97 device (use --sound)\n");
    CHECK(q == 48000);
    if (eq(mode, "info")) {
        print("AC97 48000 Hz S16LE L/R; 32 x 2048 frames, 1365 ms max, 260 KiB DMA\n");
        return 0;
    }
    long r = pcm_open();
    if (r < 0) return report("sound", r);
    if (eq(mode, "test")) return test();
    if (eq(mode, "check")) return check();
    if (eq(mode, "hold")) {
        print("PCM held\n");
        sleep_ms(30000);
        return 0;
    }
    if (eq(mode, "crash")) {
        CHECK(pcm_write(block, 2048) == 2048 && !pcm_pause(0));
        __asm__ volatile ("ud2");
    }
    return fail("usage: sound [info|test|check|hold|crash]\n");
}
