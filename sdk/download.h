#pragma once
#include "common.h"
// Spool only verified bytes, publish only after the whole response.
typedef struct {
    unsigned char data[8192];
    int used;
} Download;
static inline int download_flush(Download *d) {
    int r = call(SYS_SPOOL, 3, (uintptr_t)d->data, d->used, 0, 0);
    if (r != d->used)
        return r < 0 ? r : -EIO;
    d->used = 0;
    return 0;
}
static inline int download_push(Download *d, const unsigned char *src, int n) {
    while (n--) {
        d->data[d->used++] = *src++;
        if (d->used == sizeof d->data) {
            int r = download_flush(d);
            if (r < 0)
                return r;
        }
    }
    return 0;
}
static inline int download_publish(Download *d, const char *path, int replace) {
    int r = download_flush(d);
    return r < 0 ? r : call(SYS_SPOOL, replace ? 4 : 5, (uintptr_t)path, len(path), 0, 0);
}
static inline int download_discard(void) { return call(SYS_SPOOL, 0, 0, 0, 0, 0); }
enum {
    DL_NETWORK = 40, DL_DNS, DL_URL, DL_HTTP, DL_SHORT, DL_TLS, DL_CLOCK,
    DL_RANDOM, DL_ROOTS, DL_NAME, DL_DATE, DL_CHAIN, DL_DOWNGRADE, DL_MEMORY,
    DL_LOOP, DL_SCHEME, DL_LIMIT, DL_TIMEOUT, DL_FUTURE
};
// /bin/net --stream URL: a sequence of (header, size payload bytes).
// START, REDIRECT, FINAL (value=status) and TYPE include the terminating NUL.
// LENGTH: value=UINT64_MAX when unknown. CHUNK: value=cumulative bytes.
// A clean frame boundary, pipe EOF and child status 0 are ALL required.
typedef struct {
    uint32_t type, size;
    uint64_t value;
} DlFrame;
_Static_assert(sizeof(DlFrame) == 16, "stream protocol");
enum { DL_START = 1, DL_REDIRECT, DL_FINAL, DL_TYPE, DL_LENGTH, DL_CHUNK };
enum { DL_MAX_TEXT = 2320, DL_MAX_CHUNK = 4096 };
