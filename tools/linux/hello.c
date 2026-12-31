// Interface probe: write the first argument plus LF; exit with the second.
#include "probe.h"

int probe(const long *stack) {
    if (*stack != 3)
        return 64;
    const char *s = (const char *)stack[2], *p = (const char *)stack[3];
    int status = 0;
    if (!*p)
        return 64;
    for (; *p; ++p) {
        if (*p < '0' || *p > '9' || (status = status * 10 + *p - '0') > 255)
            return 64;
    }
    long n = 0;
    while (s[n])
        ++n;
    if (output(1, s, n) || output(1, "\n", 1))
        return 1;
    return status;
}
