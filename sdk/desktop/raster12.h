// One foreground image, no decoder tables in process. Call only for a
// near-viewport <img>, after resolving the final document URL. All child
// messages and statuses are scoped to this request and ignored after clear.
#pragma once
#include "../raster/wire12.h"
static struct {
    int worker, net, fd, busy, w, h;
    uint64_t deadline;
    size_t hdr, used;
    Ra12Header head;
    uint32_t *pixels;
} ra12 = {.fd=-1};
static void ra12_stop(int id) {
    if (id>0) {
        group(id,4);
        observe(id,0);
    }
}
static void raster12_clear(void) {
    if (ra12.fd>=0) close(ra12.fd);
    ra12_stop(ra12.net);
    ra12_stop(ra12.worker);
    br_free(ra12.pixels);
    ra12.net=ra12.worker=ra12.busy=ra12.w=ra12.h=0;
    ra12.pixels=0; ra12.fd=-1; ra12.hdr=ra12.used=0;
}
static int ra12_fallback(void) {
    raster12_clear();
    print("raster12: fallback\n");
    return -1;
}
static int raster12_get(const char *url,int secure_only) {
    raster12_clear();
    int local=eq(url,"help:sample.png");
    if ((!local && !starts(url,"https://") && (secure_only || !starts(url,"http://"))) ||
        (local && secure_only) || len(url)>=DL_MAX_TEXT) return -1;
    static const char sample[]="/bin/raster\0--sample", stream[]="/bin/raster\0--stream";
    const char *args=local?sample:stream;
    int id=call(SYS_PREPARE,(uintptr_t)args,local?sizeof sample:sizeof stream,(uintptr_t)args,0,UINT64_MAX-1);
    if (id<1) return ra12_fallback();
    ra12.worker=id;
    if (!local) {
        char net[18+DL_MAX_TEXT]="/bin/net\0--stream";
        copystr(net+18,url,DL_MAX_TEXT);
        int n=call(SYS_PREPARE,(uintptr_t)net,19+len(url),(uintptr_t)net,0,UINT64_MAX);
        if (n<1) return ra12_fallback();
        ra12.net=n;
        if (call(SYS_CONNECT,id,n,0,0,0)<0) return ra12_fallback();
    }
    ra12.fd=call(SYS_CONNECT,0,id,0,0,0);
    if (ra12.fd<0 || group(id,2)<0 || (ra12.net && group(ra12.net,2)<0))
        return ra12_fallback();
    ra12.busy=1; ra12.deadline=time_ms()+45000;
    char msg[72]="raster12: worker pid=";
    decimal(msg+len(msg),id); size_t n=len(msg); msg[n]='\n'; msg[n+1]=0;
    print(msg);
    return 0;
}
static int ra12_status(int *pidp) {
    if (*pidp<=0) return 1;
    int r=observe(*pidp,0);
    if (r==256 || r==257) return 1;
    if (r>=0) *pidp=0;
    return !r;
}
// 0 when idle/in progress; +1 exactly once on commit; -1 on failure. No
// blocking on a slow server or decoder; bound reads so input keeps priority.
static int raster12_tick(void) {
    if (!ra12.busy) return 0;
    if ((uint64_t)time_ms()>=ra12.deadline || !ra12_status(&ra12.net) ||
        !ra12_status(&ra12.worker)) return ra12_fallback();
    for (int i=0; i<8 && ra12.fd>=0; ++i) {
        WaitSource s={(uint32_t)ra12.fd,WAIT_READ};
        long ready=wait_any(&s,1,0);
        if (ready<0) return ra12_fallback();
        if (!ready) break;
        // The extra byte after the bitmap must be EOF. Never accept trailing
        // bytes, unchecked dimensions, or a partial bitmap from a dead child.
        unsigned char extra, *target=&extra;
        size_t want=1;
        if (ra12.hdr<sizeof ra12.head) {
            target=(unsigned char*)&ra12.head+ra12.hdr;
            want=sizeof ra12.head-ra12.hdr;
        } else if (ra12.used<ra12.head.bytes) {
            target=(unsigned char*)ra12.pixels+ra12.used;
            want=ra12.head.bytes-ra12.used;
            if (want>4096) want=4096;
        }
        long k=read(ra12.fd,target,want);
        if (k<0) return ra12_fallback();
        if (!k) {
            close(ra12.fd); ra12.fd=-1;
            if (ra12.hdr!=sizeof ra12.head || ra12.used!=ra12.head.bytes) return ra12_fallback();
            break;
        }
        if (target==&extra) return ra12_fallback();
        if (ra12.hdr==sizeof ra12.head) { ra12.used+=(size_t)k; continue; }
        ra12.hdr+=(size_t)k;
        if (ra12.hdr==sizeof ra12.head) {
            uint32_t w=ra12.head.w,h=ra12.head.h;
            if (ra12.head.magic!=RA12_MAGIC || !ra12_dims(w,h) || ra12.head.bytes!=w*h*4)
                return ra12_fallback();
            uint32_t *p=br_alloc(ra12.head.bytes);
            if (!ra12.busy) { br_free(p); return -1; } // reclamation cancelled this request
            if (!p) return ra12_fallback();
            ra12.pixels=p;
        }
    }
    if (ra12.fd>=0 || ra12.net || ra12.worker) return 0;
    ra12.busy=0; ra12.w=ra12.head.w; ra12.h=ra12.head.h;
    char msg[80]="raster12: ready ";
    size_t n=len(msg); n+=decimal(msg+n,ra12.w);
    msg[n++]=' '; msg[n++]='x'; msg[n++]=' '; n+=decimal(msg+n,ra12.h);
    msg[n++]='\n'; msg[n]=0; print(msg);
    return 1;
}
// Downsample into the layout's aspect-preserving box when the frame is
// narrow. Never upscale, allocate a second bitmap or draw outside the page.
static void raster12_blit(int x,int y,int clip_top,int clip_bottom,int w,int h) {
    if (!ra12.pixels || !ra12.w || !canvas) return;
    w=min(w,ra12.w); h=min(h,ra12.h);
    if (w<=0 || h<=0 || x>=W || y>=H || x<=-w || y<=-h) return;
    int x0=max(x,0), y0=max(max(y,clip_top),0);
    int x1=min(W,x+w), y1=min(min(H,clip_bottom),y+h);
    if (x1<=x0) return;
    for (int iy=y0; iy<y1; ++iy) {
        const uint32_t *row=ra12.pixels+((iy-y)*ra12.h/h)*ra12.w;
        if (w==ra12.w)
            for (int ix=x0;ix<x1;++ix) canvas[iy*W+ix]=row[ix-x];
        else
            for (int ix=x0;ix<x1;++ix) canvas[iy*W+ix]=row[(ix-x)*ra12.w/w];
    }
}
