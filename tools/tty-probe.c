// Disposable Ring 3 test. Check both foreground ownership and recovery.
#include "rustos.h"
int app_main(int argc, char **argv, char **env) {
    (void)argv;
    (void)env;
    if (argc > 1) {
        unsigned char byte;
        WaitSource in = {0, WAIT_READ};
        if (wait_any(&in, 1, 0) != -EIO)
            return 2;
        return tty(0, 1) == -EACCES && read(0, &byte, 1) == -EIO ? 42 : 1;
    }
    if (tty(0, 3) != ((25 << 16) | 80) || tty(0, 1))
        return 1;
    print("\033[?25l\033[7mprobe");
    __asm__ volatile("ud2");
    return 99;
}
