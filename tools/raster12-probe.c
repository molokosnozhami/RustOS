// QEMU-only integration probe. Normal application path through the same
// receiver, workers and parser; no test-only syscall or worker mode.
#include "desktop/gui.h"
#include "download.h"
static int cache_pages;
static void *br_alloc(size_t n) {
    if (cache_pages || !n) return 0;
    int k=(n+4095)/4096;
    long p=pages(k);
    if (p<0) return 0;
    cache_pages=k; return (void*)(uintptr_t)p;
}
static void br_free(void *p) {
    if (p) { pages(-cache_pages); cache_pages=0; }
}
#include "desktop/raster12.h"
#define CHECK(v) do { if (!(v)) { print("FAIL raster line ");number(__LINE__);print("\n");return 1; } } while(0)
static int await_image(void) {
    int r;
    do { r=raster12_tick(); if (!r) sleep_ms(10); } while (!r && ra12.busy);
    return r;
}
int app_main(int argc,char **argv,char **env) {
    (void)env;
    if (argc!=2) return 1;
    Info before;
    CHECK(info(0,0,&before)>0);
    CHECK(raster12_get("http://unit.invalid/no",1)<0);
    CHECK(raster12_get("file:/guide.txt",0)<0);
    CHECK(raster12_get("help:sample.png",1)<0);
    CHECK(raster12_get("help:sample.png",0)==0);
    CHECK(await_image()==1 && ra12.w==120 && ra12.h==72);
    CHECK(ra12.pixels[0]==0x263e52 && ra12.pixels[20*120+11]==0x13796c);
    U buf[8*8]={0}; W=H=8; canvas=buf;
    raster12_blit(-5,0,2,6,120,72);
    CHECK(!buf[0] && buf[2*8]==0x263e52 && !buf[6*8]);
    raster12_blit(0,0,0,8,8,8);
    CHECK(buf[2*8+1]==ra12.pixels[18*120+15]); // narrow box, nearest neighbour
    raster12_clear();
    CHECK(!cache_pages);
    char url[128]; CHECK(join(url,sizeof url,argv[1],"/sample.png"));
    CHECK(!raster12_get(url,0));
    CHECK(await_image()==1 && ra12.pixels[20*120+11]==0x13796c);
    raster12_clear();
    const char *rejected[]={"/bad.png","/large.png","/over.png","/unknown.png"};
    for (unsigned i=0;i<sizeof rejected/sizeof *rejected;++i) {
        CHECK(join(url,sizeof url,argv[1],rejected[i]));
        CHECK(!raster12_get(url,0) && await_image()==-1 && !ra12.pixels && !cache_pages);
    }
    CHECK(join(url,sizeof url,argv[1],"/hold.png"));
    CHECK(!raster12_get(url,0));
    sleep_ms(350);
    int id=ra12.worker;
    CHECK(id>0 && ra12.busy && !raster12_tick());
    CHECK(group(id,4)==0);  // unexpected decoder death, leave sender outstanding
    CHECK(await_image()==-1 && !ra12.worker && !ra12.net && ra12.fd<0 && !cache_pages);
    CHECK(!raster12_get("help:sample.png",0) && await_image()==1);
    raster12_clear();
    Info after;
    CHECK(info(0,0,&after)>0 && before.v[6]==after.v[6] && before.v[7]==after.v[7] &&
          before.v[11]==after.v[11]);
    print("PASS raster12: PNG local/network, CRC, size, mixed content, clip, kill, recover, tasks/fds/statuses\n");
    return 0;
}
