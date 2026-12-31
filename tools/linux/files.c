// Check the initial stack, Linux errno convention and regular file operations.
// Print the final four bytes of the file, with its size checked via stat(2).
#include "probe.h"
#include <elf.h>
#include <errno.h>
#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>

#define CHECK(test) do { if (!(test)) return __LINE__; } while (0)
static char buf[4];

static int equal(const char *p, const char *q) {
    while (*p && *p == *q)
        ++p, ++q;
    return *p == *q;
}

int probe(const long *stack) {
    CHECK(((long)stack & 15) == 0 && stack[0] == 2 && !stack[3]);
    const long *env = stack + 4;
    int locale = 0, pages = 0, entry = 0, headers = 0;
    for (; *env; ++env)
        locale |= equal((const char *)*env, "LC_ALL=C");
    CHECK(locale);
    for (const long *a = env + 1; a[0] != AT_NULL; a += 2) {
        if (a[0] == AT_PAGESZ)
            pages = a[1] == 4096;
        if (a[0] == AT_ENTRY)
            entry = a[1] != 0;
        if (a[0] == AT_PHDR)
            headers = ((const Elf64_Phdr *)a[1])->p_type != PT_NULL;
    }
    CHECK(pages && entry && headers);
    CHECK(!buf[0] && !buf[1] && !buf[2] && !buf[3]);
    CHECK(raw(9999, 0, 0, 0, 0) == -ENOSYS);
    CHECK(raw(__NR_write, 1, 0, 1, 0) == -EFAULT);
    CHECK(raw(__NR_close, -1, 0, 0, 0) == -EBADF);

    struct stat one, two;
    long path = stack[2];
    long fd = raw(__NR_openat, AT_FDCWD, path, O_RDONLY, 0);
    CHECK(fd >= 0);
    CHECK(raw(__NR_fstat, fd, (long)&one, 0, 0) == 0);
    CHECK(raw(__NR_newfstatat, AT_FDCWD, path, (long)&two, 0) == 0);
    CHECK(one.st_size >= 4 && two.st_size == one.st_size && S_ISREG(one.st_mode));
    CHECK(raw(__NR_lseek, fd, -4, SEEK_END, 0) == one.st_size - 4);
    CHECK(raw(__NR_read, fd, (long)buf, 4, 0) == 4);
    CHECK(raw(__NR_lseek, fd, 0, SEEK_CUR, 0) == one.st_size);
    CHECK(raw(__NR_read, fd, (long)buf, 4, 0) == 0);
    CHECK(raw(__NR_close, fd, 0, 0, 0) == 0);
    CHECK(raw(__NR_read, fd, (long)buf, 4, 0) == -EBADF);
    return output(1, buf, 4);
}
