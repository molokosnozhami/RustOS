#pragma once
#include "rustos.h"
int eq(const char *a, const char *b) {
    while (*a && *a == *b) {
        a++;
        b++;
    }
    return *a == *b;
}
int starts(const char *s, const char *prefix) {
    while (*prefix)
        if (*s++ != *prefix++)
            return 0;
    return 1;
}
int contains(const char *s, char c) {
    while (*s)
        if (*s++ == c)
            return 1;
    return 0;
}
int join(char *buf, size_t cap, const char *a, const char *b) {
    size_t i = 0;
    while (*a && i + 1 < cap)
        buf[i++] = *a++;
    int first = !*a;
    while (*b && i + 1 < cap)
        buf[i++] = *b++;
    buf[i] = 0;
    return first && !*b;
}
int integer(const char *s) {
    int n = 0;
    if (!*s)
        return -1;
    while (*s) {
        if (*s < '0' || *s > '9' || n > 214748364 || (n == 214748364 && *s > '7'))
            return -1;
        n = n * 10 + (*s++ - '0');
    }
    return n;
}
int decimal(char *s, uint64_t v) {
    int n = 0;
    if (v >= 10)
        n = decimal(s, v / 10);
    s[n++] = '0' + v % 10;
    s[n] = 0;
    return n;
}
void err(const char *s) { write_all(2, s, len(s)); }
int report(const char *what, int code) {
    err(what);
    err(": ");
    const char *why = code == -ENOENT    ? "not found"
                      : code == -ENOSPC  ? "disk full"
                      : code == -EACCES  ? "access denied"
                      : code == -EBUSY   ? "busy"
                      : code == -ENOMEM  ? "out of memory"
                      : code == -EEXIST  ? "already exists"
                      : code == -ENOEXEC ? "unsupported ELF"
                      : code == -ENOTDIR ? "not a directory"
                      : code == -EISDIR  ? "is a directory"
                      : code == -E2BIG   ? "argument limit"
                      : code == -EPIPE   ? "broken pipe"
                                         : "operation failed";
    err(why);
    err("\n");
    return 1;
}
typedef struct {
    uint64_t v[12];
    char name[32];
} Info;
_Static_assert(sizeof(Info) == 128, "record size");
static inline int memory_info(const char *cmd, const char *p) {
    Info a;
    int disk = eq(cmd, "df");
    if (info(disk, 0, &a) < 0)
        return fail("info failed\n");
    if (disk) {
        print("RustFS v");
        number(a.v[3]);
        print(" | blocks (512 B): ");
        number(a.v[0]);
        print(" total, ");
        number(a.v[0] - a.v[1]);
        print(" used, ");
        number(a.v[1]);
        print(" free | entries: ");
        number(a.v[2]);
        print("\n");
    } else {
        print("BIOS usable RAM: ");
        number(a.v[0]);
        print(" KiB\nFree: ");
        number(a.v[1]);
        print(" KiB\n");
        print("Used incl. low reserve: ");
        number(a.v[0] - a.v[1]);
        print(" KiB\n");
        if (eq(p, "-v")) {
            print("tasks=");
            number(a.v[6]);
            print(" handles=");
            number(a.v[7]);
            print(" statuses=");
            number(a.v[11]);
            print(" free=");
            number(a.v[1] / 4);
            print(" tables=");
            number(a.v[3]);
            print(" heap=");
            number(a.v[4]);
            print(" B\n");
        }
    }
    return 0;
}
