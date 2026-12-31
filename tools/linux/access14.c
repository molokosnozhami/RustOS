// Linux x86-64 control probe. No OS-specific #ifdef or special binary header.
// argv[1] contains exactly "alpha". argv[2] exists, but must be unreadable.
#include "probe.h"
#include <errno.h>
#include <fcntl.h>
#include <sys/stat.h>
#define CHECK(e) do { if (!(e)) return __LINE__; } while (0)
int probe(const long *stack) {
    CHECK(stack[0] == 3);
    long fd = raw(__NR_openat, AT_FDCWD, stack[2], O_RDONLY, 0);
    CHECK(fd >= 0);
    char b[8];
    CHECK(raw(__NR_read, fd, (long)b, sizeof b, 0) == 5);
    CHECK(b[0]=='a' && b[1]=='l' && b[2]=='p' && b[3]=='h' && b[4]=='a');
    CHECK(raw(__NR_close, fd, 0, 0, 0) == 0);
    CHECK(raw(__NR_openat, AT_FDCWD, stack[3], O_RDONLY, 0) == -EACCES);
    CHECK(raw(__NR_openat, AT_FDCWD, stack[2], O_WRONLY, 0) == -EACCES);
    return 0;
}
