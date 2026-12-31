// Interface probe: ASCII lowercase -> uppercase. Preserve all other bytes.
#include "probe.h"

static char buf[8192];
int probe(const long *stack) {
    (void)stack;
    for (;;) {
        long n = raw(__NR_read, 0, (long)buf, sizeof buf, 0);
        if (n < 0)
            return 1;
        if (!n)
            return output(2, "EOF\n", 4);
        for (long i = 0; i < n; ++i)
            if (buf[i] >= 'a' && buf[i] <= 'z')
                buf[i] -= 'a' - 'A';
        if (output(1, buf, n))
            return 2;
    }
}
