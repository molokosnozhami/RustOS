// One sbrk owner per browser process, including its resizable viewport.
// Adjacent holes coalesce; whole trailing pages immediately return to RustOS.
typedef struct BrMem BrMem;
struct BrMem { BrMem *prev, *next; size_t size; int vacant; };
static BrMem *br_first, *br_last;
static int br_reclaim(void);
static void br_join(BrMem *p) {
    BrMem *q = p->next;
    p->size += sizeof *q + q->size;
    p->next = q->next;
    if (p->next) p->next->prev = p;
    else br_last = p;
}
static void br_free(void *ptr) {
    if (!ptr) return;
    BrMem *p = (BrMem *)ptr - 1;
    p->vacant = 1;
    if (p->next && p->next->vacant) br_join(p);
    if (p->prev && p->prev->vacant) { p = p->prev; br_join(p); }
    if (!p->next) {
        uintptr_t end = (uintptr_t)(p+1) + p->size;
        uintptr_t keep = ((uintptr_t)(p+1) + 4095) & ~(uintptr_t)4095;
        if (((uintptr_t)p & 4095) == 0) {
            keep = (uintptr_t)p;
            br_last = p->prev;
            if (br_last) br_last->next = 0;
            else br_first = 0;
        } else p->size = keep - (uintptr_t)(p+1);
        if (end > keep) pages(-(long)((end - keep) / 4096));
    }
}
static void *br_alloc(size_t n) {
    if (!n || n > 32*1024*1024) return 0;
    n = (n + 15) & ~(size_t)15;
    for (;;) {
        BrMem *p = br_first;
        for (; p; p = p->next) if (p->vacant && p->size >= n) break;
        if (!p) {
            if (br_last && br_last->vacant) {
                size_t k = (n - br_last->size + 4095) / 4096;
                if (pages(k) >= 0) { p = br_last; p->size += k*4096; }
            } else {
                size_t k = (n + sizeof(BrMem) + 4095)/4096;
                long a = pages(k);
                if (a >= 0) {
                    p = (BrMem *)a;
                    *p = (BrMem){br_last, 0, k*4096-sizeof *p, 1};
                    if (br_last) br_last->next = p;
                    else br_first = p;
                    br_last = p;
                }
            }
        }
        if (!p) { if (br_reclaim()) continue; return 0; }
        if (p->size >= n + sizeof *p + 16) {
            BrMem *q = (BrMem *)((char *)(p+1)+n);
            *q = (BrMem){p, p->next, p->size-n-sizeof *q, 1};
            if (q->next) q->next->prev=q; else br_last=q;
            p->next=q; p->size=n;
        }
        p->vacant=0;
        return p+1;
    }
}
// GUI 22 publishes a pointer, not a copy. Until the next successful publish,
// the WM may still repaint the OLD frame. Never recycle it for document data.
static U *br_previous_canvas;
static int br_surface(int w,int h) {
    if (w<1 || w>1024 || h<1 || h>768) return 0;
    int need=w*h;
    if (need!=allocated) {
        U *next=br_alloc((size_t)need*4);
        if (next) {
            if (br_previous_canvas) br_free(canvas);
            else br_previous_canvas=canvas;
            canvas=next; allocated=need;
        } else if (need>allocated) {
            // Keep at least the existing viewport usable, including Ctrl+W.
            W=min(W,w);H=min(H,h);return 0;
        }
    }
    W=w; H=h; return 1;
}
