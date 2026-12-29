#include "rustos.h"

int app_main(int argc, char **argv, char **envp) {
    (void)envp;
    if (argc > 2) return fail("usage: count [file]\n");
    int fd = argc == 2 ? open(argv[1], O_READ) : 0;
    if (fd < 0) return fail("count: cannot open\n");
    unsigned char buf[8192];
    uint64_t lines = 0, bytes = 0;
    int tail = 0;
    for (;;) {
        int64_t n = read(fd, buf, sizeof buf);
        if (n < 0) return fail("count: read failed\n");
        if (!n) break;
        bytes += n;
        for (int64_t i = 0; i < n; ++i) lines += buf[i] == '\n';
        tail = buf[n-1] != '\n';
    }
    close(fd);
    print("bytes="); number(bytes);
    print(" lines="); number(lines + tail); print("\n");
    return 0;
}
