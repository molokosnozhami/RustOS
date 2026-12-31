#pragma once
#include <stdint.h>
enum {
    RA12_DIM = 512, RA12_AREA = 65536, RA12_FILE = 256*1024,
    RA12_ARENA = 2*1024*1024, RA12_MAGIC = 0x32314152
};
typedef struct { uint32_t magic, w, h, bytes; } Ra12Header;
_Static_assert(sizeof(Ra12Header) == 16, "raster wire format");
static inline int ra12_dims(uint32_t w, uint32_t h) {
    return w && h && w <= RA12_DIM && h <= RA12_DIM && w*h <= RA12_AREA;
}
