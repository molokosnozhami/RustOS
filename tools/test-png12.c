// Model of exactly the guest decoder, not a second PNG implementation.
// cc -std=c11 -O2 tools/test-png12.c -o target/test-png12 && target/test-png12
#include <assert.h>
#include <stdio.h>
#include "../sdk/raster/decode12.h"
static _Alignas(16) unsigned char memory[RA12_ARENA];
static size_t mapped,limit;
static void *ra12_pages(int n) {
    size_t bytes=(size_t)n*4096;
    if (bytes>limit-mapped) return NULL;
    void *p=memory+mapped; mapped+=bytes; return p;
}
static void reset(size_t cap) {
    mapped=0;limit=cap;ra12_base=NULL;ra12_used=ra12_reserved=0;
}
static void put32(unsigned char *dst,uint32_t v) {
    dst[0]=v>>24;dst[1]=v>>16;dst[2]=v>>8;dst[3]=v;
}
int main(void) {
    unsigned char file[4096]; Ra12Header h;
    FILE *f=fopen("sdk/desktop/help12/sample.png","rb");assert(f);
    size_t n=fread(file,1,sizeof file,f);assert(feof(f));fclose(f);
    reset(sizeof memory);
    uint32_t *p=ra12_decode(file,n,&h);
    assert(p && h.w==120 && h.h==72 && h.bytes==120*72*4);
    assert(p[0]==0x263e52 && p[20*120+11]==0x13796c);
    printf("sample PNG %zu B, XRGB %u B, worker arena used %zu B (mapped %zu B)\n",
           n,h.bytes,ra12_used,mapped);
    reset(4096);
    assert(!ra12_decode(file,n,&h)); // valid image, artificially scarce pages
    reset(sizeof memory);
    for (size_t i=0; i<n; ++i)
        assert(!ra12_decode(file,i,&h) && !mapped); // every truncated prefix, before inflate
    assert(!ra12_decode(file,n+1,&h) && !mapped); // trailing bytes after IEND
    file[n-1]^=1;
    assert(!ra12_decode(file,n,&h) && !mapped);
    file[n-1]^=1;
    put32(file+16,513);put32(file+29,ra12_crc(file+12,17));
    assert(!ra12_decode(file,n,&h) && !mapped);
    put32(file+16,512);put32(file+20,512);put32(file+29,ra12_crc(file+12,17));
    assert(!ra12_decode(file,n,&h) && !mapped); // both axes allowed; area too large
    put32(file+16,120);put32(file+20,72);file[28]=1;put32(file+29,ra12_crc(file+12,17));
    assert(!ra12_decode(file,n,&h) && !mapped); // unsupported interlace
    assert(!ra12_dims(0,5) && !ra12_dims(128,513));
    assert(ra12_dims(512,128) && !ra12_dims(512,129));
    puts("PASS PNG model: exact sample, allocation refusal, pre-inflate rejection");
    return 0;
}
