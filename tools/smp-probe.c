// Standalone ELF64 probe, specifically for QEMU's 4 contiguous xAPIC IDs.
// Observe the local APIC ID directly in Ring 3, independent of kernel stats.
#include "rustos.h"

static int run(void) {
    int64_t own = pid();
    unsigned mask = 0;
    sleep_ms(150);
    int64_t end = time_ms() + 900;
    do {
        int64_t addr = pages(1);
        if (addr <= 0) return 90;
        volatile uint64_t *page = (volatile uint64_t *)addr;
        if (*page) return 91;
        *page = own;
        for (int i = 0; i < 128; i++) {
            unsigned a, b, c, d;
            __asm__ volatile ("cpuid" : "=a"(a), "=b"(b), "=c"(c), "=d"(d) : "a"(1), "c"(0));
            unsigned apic = b >> 24;
            if (apic > 3) return 92;
            mask |= 1u << apic;
            for (int j = 0; j < 16384; j++)
                page[1] += *page;
        }
        if (*page != (uint64_t)own || page[1] != (uint64_t)own * 128 * 16384 ||
            pid() != own || pages(-1) != addr + 4096)
            return 93;
    } while (time_ms() < end);
    return mask;
}

int app_main(int argc, char **argv, char **envp) {
    (void)argv;
    (void)envp;
    if (argc > 1) return run();
    const char child[] = "/bin/smp-probe\0worker";
    int kids[8];
    for (unsigned i = 0; i < 8; i++) {
        kids[i] = spawn(child, sizeof child);
        if (kids[i] < 0) return fail("spawn failed\n");
    }
    unsigned seen = 0, migrated = 0;
    for (unsigned i = 0; i < 8; i++) {
        int status = wait(kids[i]);
        if (status <= 0 || status > 15) return fail("child context failed\n");
        seen |= status;
        if (status & (status - 1)) migrated++;
    }
    print("ELF xAPIC mask=");
    number(seen);
    print(" migrated=");
    number(migrated);
    print("\n");
    if (seen != 15 || !migrated) return fail("expected four CPUs and migration\n");
    print("PASS SMP ELF\n");
    return 0;
}
