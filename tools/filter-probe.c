// Feed a non-seekable input without storing a second copy on the test volume.
#include "common.h"

int app_main(int argc, char **argv, char **envp) {
    (void)envp;
    if (argc < 2)
        return 2;
    unsigned char data[8192];
    for (size_t i = 0; i < sizeof data; ++i)
        data[i] = 'a';
    for (int n = integer(argv[1]); n > 0; --n)
        if (write_all(1, data, sizeof data) < 0)
            return 1;
    if (argc > 2) {
        write_all(2, "ready!\n", 7);
        sleep_ms(60000);
    }
    return write_all(1, "end", 3) < 0;
}
