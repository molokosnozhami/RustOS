// Userspace only, one image per process. ra12_pages(n) extends the arena
// established at brk(0). Process exit releases all allocations, even on failure.
#pragma once
#include "wire12.h"
#include <stdint.h>
#include <stddef.h>
#include <string.h>
static void *ra12_pages(int n);
static unsigned char *ra12_base;
static size_t ra12_used, ra12_reserved;

static void *ra12_alloc(size_t n) {
    if (!n || n > RA12_ARENA) return NULL;
    n = (n+15) & ~(size_t)15;
    if (n > RA12_ARENA - ra12_used) return NULL;
    size_t end = ra12_used + n;
    if (end > ra12_reserved) {
        size_t delta = (end - ra12_reserved + 4095)/4096;
        void *p = ra12_pages((int)delta);
        if (!p) return NULL;
        if (!ra12_base) ra12_base = p;
        ra12_reserved += delta*4096;
    }
    void *result = ra12_base + ra12_used;
    ra12_used = end;
    return result;
}
static void *ra12_realloc(void *ptr, size_t old, size_t n) {
    void *p = ra12_alloc(n);
    if (p && ptr) memcpy(p, ptr, old < n ? old : n);
    return p;
}

#define STB_IMAGE_IMPLEMENTATION
#define STBI_ONLY_PNG
#define STBI_NO_STDIO
#define STBI_NO_LINEAR
#define STBI_NO_THREAD_LOCALS
#define STBI_NO_SIMD
#define STBI_NO_FAILURE_STRINGS
#define STBI_MAX_DIMENSIONS RA12_DIM
#define STBI_MALLOC(n) ra12_alloc(n)
#define STBI_REALLOC_SIZED(p,old,n) ra12_realloc(p,old,n)
#define STBI_FREE(p) ((void)(p))
#define STBI_ASSERT(x) ((void)0)
// PNG-only leaves unused entry points inside the unmodified upstream file.
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wunused-function"
#pragma GCC diagnostic ignored "-Wunused-parameter"
#include "vendor/stb_image.h"
#pragma GCC diagnostic pop

static uint32_t ra12_be(const unsigned char *p) {
    return (uint32_t)p[0]<<24 | (uint32_t)p[1]<<16 | (uint32_t)p[2]<<8 | p[3];
}
static uint32_t ra12_crc(const unsigned char *p, size_t n) {
    uint32_t c = ~0u;
    while (n--) {
        c ^= *p++;
        for (int i=0; i<8; ++i) c = (c>>1) ^ (0xedb88320u & -(c&1));
    }
    return ~c;
}
// Tight subset (8-bit, non-interlaced, non-animated). For indexed colour
// require a complete palette: all possible byte indices must be defined.
static int ra12_check(const unsigned char *p, size_t n, Ra12Header *h) {
    static const unsigned char sig[] = {137,80,78,71,13,10,26,10};
    if (n < 45 || n > RA12_FILE || memcmp(p,sig,8)) return 0;
    int data = 0, after_data = 0, palette = 0, want_palette = 0;
    for (size_t i=8; i+12<=n;) {
        uint32_t k = ra12_be(p+i);
        const unsigned char *tag = p+i+4, *v = tag+4;
        if (k > n-i-12 || ra12_crc(tag,k+4) != ra12_be(v+k)) return 0;
        if (i == 8) {
            if (k!=13 || memcmp(tag,"IHDR",4)) return 0;
            uint32_t w = ra12_be(v), y = ra12_be(v+4);
            unsigned type = v[9];
            if (!ra12_dims(w,y) || v[8]!=8 || v[10] || v[11] || v[12] ||
                !(type==0 || type==2 || type==3 || type==4 || type==6)) return 0;
            want_palette = type == 3;
            *h = (Ra12Header){RA12_MAGIC,w,y,w*y*4};
        } else if (!memcmp(tag,"IDAT",4)) {
            if (after_data || (want_palette && !palette)) return 0;
            data = 1;
        } else if (!memcmp(tag,"IEND",4)) {
            return data && k==0 && i+12==n;
        } else if (!memcmp(tag,"PLTE",4)) {
            if (palette || data || k < 3 || k%3 || k>768 || (want_palette && k!=768)) return 0;
            palette = 1;
        } else {
            if (!(tag[0]&32) || !memcmp(tag,"acTL",4)) return 0;
            if (data) after_data = 1;
        }
        i += k+12;
    }
    return 0;
}
static uint32_t *ra12_decode(const unsigned char *p, size_t n, Ra12Header *head) {
    if (!ra12_check(p,n,head)) return NULL;
    int w=0,h=0,channels=0;
    unsigned char *rgba=stbi_load_from_memory(p,(int)n,&w,&h,&channels,4);
    if (!rgba || w!=(int)head->w || h!=(int)head->h) return NULL;
    // Composite alpha onto a neutral light matte, not untrusted frame chrome.
    for (int i=0; i<w*h; ++i) {
        unsigned char *b=rgba+4*i;
        unsigned a=b[3], matte=240*(255-a)+127;
        unsigned r=(b[0]*a+matte)/255,g=(b[1]*a+matte)/255,bl=(b[2]*a+matte)/255;
        uint32_t xrgb=r<<16 | g<<8 | bl;
        memcpy(b,&xrgb,sizeof xrgb);
    }
    return (uint32_t*)rgba;
}
