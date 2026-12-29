#include "rustos.h"

int app_main(int argc, char **argv, char **envp) {
    (void)envp;
    if (argc != 3) return fail("usage: copy source destination\n");
    FileInfo src, dst;
    int in = open(argv[1], O_READ);
    if (in < 0 || stat(argv[1], &src) < 0) return fail("copy: cannot open source\n");
    int status = stat(argv[2], &dst);
    if (status == 0 && dst.id == src.id) return fail("copy: same file\n");
    if (status != -ENOENT && (status != 0 || dst.directory)) return fail("copy: invalid target\n");

    // A private name on this volume. Never truncate even a stale temporary.
    char temp[] = "/.copy-0000000000";
    uint64_t id = pid();
    for (int j = sizeof temp - 2; j >= 7; --j, id /= 10) temp[j] += id % 10;
    int out = open(temp, O_WRITE | O_CREATE | O_EXCL);
    if (out < 0) return fail(out == -ENOSPC ? "copy: disk full\n" : "copy: cannot create temporary\n");
    unsigned char buf[8192];
    int64_t rc = 0;
    for (;;) {
        int64_t n = read(in, buf, sizeof buf);
        if (n <= 0) { rc = n; break; }
        rc = write_all(out, buf, n);
        if (rc < 0) break;
    }
    close(out);
    if (rc == 0) rc = rename(temp, argv[2]);
    close(in);
    if (rc < 0) {
        unlink(temp);
        return fail(rc == -ENOSPC ? "copy: disk full\n" : "copy: failed to publish\n");
    }
    return 0;
}
