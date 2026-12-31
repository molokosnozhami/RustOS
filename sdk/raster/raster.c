// /bin/raster worker: only stdin from the downloader and stdout to the
// browser. No path, terminal, network, clipboard, or execution authority.
#include "download.h"
#include "decode12.h"
#include "raster12-sample.h"

static void *ra12_pages(int n) {
    int64_t p = pages(n);
    return p < 0 ? NULL : (void*)(uintptr_t)p;
}
// Return 0 only for clean EOF before any bytes; -1 for short/failed reads.
static int exact(void *dst, size_t n) {
    size_t pos = 0;
    while (pos<n) {
        long k = read(0,(unsigned char*)dst+pos,n-pos);
        if (k<=0) return !k && !pos ? 0 : -1;
        pos += (size_t)k;
    }
    return 1;
}
static int stream(const unsigned char **bytes, size_t *size) {
    unsigned char text[DL_MAX_TEXT], *input = NULL;
    size_t used=0, reserved=0;
    uint64_t expected=UINT64_MAX;
    unsigned stage=0,hops=0;
    DlFrame f;
    int r;
    while ((r=exact(&f,sizeof f))==1) {
        if (f.type==DL_LENGTH) {
            if (stage!=3 || f.size || (f.value!=UINT64_MAX && f.value>RA12_FILE)) return 0;
            stage=4; expected=f.value;
        } else if (f.type==DL_CHUNK) {
            if (stage!=4 || !f.size || f.size>DL_MAX_CHUNK || f.size>RA12_FILE-used ||
                f.value!=used+f.size || f.value>expected) return 0;
            if (used+f.size>reserved) {
                size_t d=(used+f.size-reserved+4095)/4096;
                void *p=ra12_pages((int)d);
                if (!p) return 0;
                if (!input) input=p;
                reserved+=d*4096;
            }
            if (exact(input+used,f.size)!=1) return 0;
            used+=f.size;
        } else {
            if (!f.size || f.size>sizeof text || exact(text,f.size)!=1 || text[f.size-1]) return 0;
            if (f.type==DL_START && !stage) stage=1;
            else if (f.type==DL_REDIRECT && stage==1 && ++hops<=16) continue;
            else if (f.type==DL_FINAL && stage==1 && f.value>=200 && f.value<300) stage=2;
            else if (f.type==DL_TYPE && stage==2) stage=3;
            else return 0;
        }
    }
    if (r<0 || stage!=4 || !used || (expected!=UINT64_MAX && used!=expected)) return 0;
    *bytes=input; *size=used;
    return 1;
}
int app_main(int argc, char **argv, char **env) {
    (void)env;
    if (rights()!=CAP_NOEXEC || argc!=2) return 1;
    const unsigned char *p=NULL;
    size_t n=0;
    if (eq(argv[1],"--sample")) { p=ra12_sample; n=sizeof ra12_sample; }
    else if (!eq(argv[1],"--stream") || !stream(&p,&n)) return 1;
    Ra12Header head;
    uint32_t *image=ra12_decode(p,n,&head);
    if (!image || write_all(1,&head,sizeof head)<0 || write_all(1,image,head.bytes)<0) return 1;
    return 0;
}
