// UTF-8 reader; no syscall, fetch, file, clipboard or command authority here.
// Include after gui.h and the client's br_alloc/br_free. All positions are
// stable byte offsets into normalized UTF-8, never framebuffer coordinates.
#pragma once
enum { BR_BOLD=1, BR_EM=2, BR_CODE=4, BR_HEAD=8, BR_QUOTE=16, BR_PRE=32, BR_TABLE=64,
       BR_HIDDEN=128 };
enum { BR_BODY=-1, BR_LINK=-2, BR_PANEL=-3, BR_ACCENT=-4 };
typedef struct {
    int fg,bg,link,wide,img;
    short left,width,size,gap;
    unsigned short flags;
} BrStyle;
typedef struct { int pos; BrStyle s; } BrRun;
typedef struct { int pos; char *name; } BrRef;
typedef struct { BrRef src; int w,h; } BrImage;
typedef struct { int pan,width,cols[16],col,cell,ncol; } BrWide;
// References live as long as their document. Pool their strings so that a
// link-heavy page doesn't cause a heap traversal for every single attribute.
typedef struct BrStrings {
    struct BrStrings *next;
    size_t used;
    char data[4096-2*sizeof(size_t)];
} BrStrings;
typedef struct { int a,b,y,h,x,px,wide,mark,nmark; } BrLine;
typedef struct { BrStyle s; int tag,block,count; } BrFrame;
enum { BR_FG, BR_BG, BR_LEFT, BR_WIDTH, BR_SIZE, BR_GAP, BR_DISPLAY, BR_PROP };
typedef struct { int set,val[BR_PROP]; } BrDecl;
typedef struct { char key[64]; BrDecl dec; int priority; } BrRule;
typedef struct {
    char *text, *sheet;
    int len,ctext,nsheet,csheet;
    BrRun *runs; int nruns,cruns;
    BrRef *links,*ids; int nlinks,clinks,nids,cids;
    BrStrings *strings; int string_bytes;
    BrImage *images; int nimages,cimages;
    BrWide *wides; int nwides,cwides;
    BrLine *lines; int nlines,clines;
    struct BrMark { int pos,x; } *marks; int nmarks,cmarks;
    BrFrame *stack; int depth,cstack;
    BrRule *rules; int nrules,crules;
    int height,width,reader,zoom,laid,invalid,plain,script;
    const char *error;
    // Lexical state and nesting belong to THIS document (also while inactive).
    int state,quote,skiptag,ntok,comment,raw,match,rawend,skipcss,bom,cr;
    int pending,space,nent,utf,utfmin; U scalar;
    char token[2049],entity[20],title[128]; int ntit;
} BrDoc;
static inline int br_low(int x){return x>='A'&&x<='Z'?x+32:x;}
static inline int br_ws(int x){return x==' '||x=='\t'||x=='\n'||x=='\r'||x=='\f';}
static inline int br_alpha(int x){return br_low(x)>='a'&&br_low(x)<='z';}
static inline int br_digit(int x){return x>='0'&&x<='9';}
static inline int br_eq(const char *a,const char *b){
    while(*a&&*b&&*a==*b){a++;b++;}return *a==*b;
}
static inline int br_ieq(const char *a,const char *b){
    while(*a&&*b&&br_low(*a)==br_low(*b)){a++;b++;}return br_low(*a)==br_low(*b);
}
static inline int br_hex(int c){return br_digit(c)?c-'0':br_low(c)>='a'&&br_low(c)<='f'?br_low(c)-'a'+10:-1;}
static inline int br_fail(BrDoc *d,const char *s){if(!d->error)d->error=s;return 0;}
static inline void br_bytes(void *to,const void *from,int n){
    char *a=to;const char *b=from;while(n--)*a++=*b++;
}
// Resource limits are byte budgets per operation/document, not tab counts.
static inline void *br_grow(BrDoc *d,void *v,int *cap,int n,int unit,int limit){
    if(n<=*cap)return v;
    int c=max(8,*cap*2);
    c=min(limit/unit,max(c,n));
    if(c<n){br_fail(d,"Документ превышает бюджет чтения");return v;}
    void *p=br_alloc((size_t)c*unit);
    if(!p){br_fail(d,"Недостаточно памяти для страницы");return v;}
    if(v){br_bytes(p,v,*cap*unit);br_free(v);}
    *cap=c;return p;
}
#define BR_GROW(d,v,c,n,lim) ((d)->v=br_grow((d),(d)->v,&(d)->c,(n),sizeof(*(d)->v),(lim)))
static inline char *br_string(BrDoc *d,const char *s){
    if(d->error)return "";
    size_t n=len(s)+1;
    BrStrings *b=d->strings;
    if(!b||n>sizeof b->data-b->used){
        if(n>sizeof b->data||d->string_bytes+(int)sizeof *b>1024*1024){
            br_fail(d,"Превышен бюджет ссылок");return "";
        }
        b=br_alloc(sizeof *b);
        if(!b){br_fail(d,"Недостаточно памяти для ссылки");return "";}
        b->next=d->strings;b->used=0;
        d->strings=b;d->string_bytes+=sizeof *b;
    }
    char *p=b->data+b->used;br_bytes(p,s,n);b->used+=n;return p;
}
static inline void br_init(BrDoc *d,int plain){
    *d=(BrDoc){.plain=plain,.invalid=0,.laid=-1};
}
static inline void br_drop(BrDoc *d){
    while(d->strings){
        BrStrings *b=d->strings;d->strings=b->next;br_free(b);
    }
    void *a[]={d->text,d->sheet,d->runs,d->links,d->ids,d->images,d->wides,d->lines,d->marks,d->stack,d->rules};
    for(unsigned i=0;i<sizeof a/sizeof *a;i++)if(a[i])br_free(a[i]);
    br_init(d,0);
}
static inline BrStyle br_default(void){
    return (BrStyle){.fg=BR_BODY,.bg=BR_BODY,.link=-1,.wide=-1,.img=-1,.size=1};
}
static inline BrStyle br_cur(BrDoc *d){return d->depth?d->stack[d->depth-1].s:br_default();}
static inline int br_same(BrStyle a,BrStyle b){
    return a.fg==b.fg&&a.bg==b.bg&&a.link==b.link&&a.wide==b.wide&&a.img==b.img&&a.left==b.left&&
           a.width==b.width&&a.size==b.size&&a.gap==b.gap&&a.flags==b.flags;
}
static inline void br_put(BrDoc *d,U c,BrStyle s){
    if(d->error)return;
    if(!d->nruns||!br_same(d->runs[d->nruns-1].s,s)){
        BR_GROW(d,runs,cruns,d->nruns+1,2*1024*1024);if(d->error)return;
        d->runs[d->nruns++]=(BrRun){d->len,s};
    }
    BR_GROW(d,text,ctext,d->len+5,4*1024*1024);if(d->error)return;
    d->len+=encode(c,d->text+d->len);d->text[d->len]=0;
    if((s.flags&BR_TABLE)&&s.wide>=0){
        BrWide *w=d->wides+s.wide;
        if(c=='\n'){w->col=w->cell=0;}
        else if(c=='\t'){w->col++;w->cell=0;w->ncol=max(w->ncol,w->col);}
        else if(w->col<16){
            w->cell+=8*s.size;
            if(w->cell>w->cols[w->col]){
                w->cols[w->col]=w->cell;
                // Other rows' column boundaries are read at paint/hit time.
            }
        }
    }
}
static inline void br_break(BrDoc *d){d->space=0;d->pending=1;}
static inline int br_next_pos(BrDoc *d){
    return d->len+(d->pending&&d->len&&d->text[d->len-1]!='\n');
}
static inline void br_flushbreak(BrDoc *d,BrStyle s){
    if(d->pending&&d->len&&d->text[d->len-1]!='\n')br_put(d,'\n',s);
    d->pending=0;
}
static inline void br_cp(BrDoc *d,U c,BrStyle s){
    if(!d->bom++){if(c==0xfeff)return;}
    if(s.flags&BR_HIDDEN)return;
    if(c=='\r'){c='\n';d->cr=1;}
    else if(c=='\n'&&d->cr){d->cr=0;return;}
    else d->cr=0;
    if(!(s.flags&BR_CODE)&&!d->plain&&br_ws(c)){d->space=1;return;}
    if(c<32&&c!='\n'&&c!='\t')c='?';
    br_flushbreak(d,s);
    if(d->space&&d->len&&d->text[d->len-1]!='\n'&&d->text[d->len-1]!='\t')br_put(d,' ',s);
    d->space=0;br_put(d,c,s);
}
// UTF-8 decoder rejects overlong scalars, surrogates and out-of-range values.
static inline void br_byte(BrDoc *d,int c,BrStyle s){
    if(d->utf){
        if((c&192)==128){
            d->scalar=(d->scalar<<6)|(c&63);
            if(!--d->utf)br_cp(d,d->scalar<(U)d->utfmin||d->scalar>0x10ffff||
                (d->scalar>=0xd800&&d->scalar<=0xdfff)?0xfffd:d->scalar,s);
            return;
        }
        br_cp(d,0xfffd,s);d->utf=0;
    }
    if(c<128)br_cp(d,c,s);
    else if(c>=194&&c<=244){
        d->utf=c<224?1:c<240?2:3;d->scalar=c&(127>>(d->utf+1));d->utfmin=d->utf==1?128:d->utf==2?2048:65536;
    }else br_cp(d,0xfffd,s);
}
static inline U br_entity(const char *s){
    if(*s=='#'){
        ++s;int base=10;if(*s=='x'||*s=='X'){base=16;s++;}
        U v=0;if(!*s)return 0;
        while(*s){int k=br_hex(*s++);if(k<0||k>=base||v>0x10ffff/(U)base)return 0;v=v*base+k;}
        return !v||v>0x10ffff||(v>=0xd800&&v<=0xdfff)?0xfffd:v;
    }
    static const char *const n[]={"amp","lt","gt","quot","apos","nbsp","mdash","ndash","laquo","raquo","copy"};
    static const U val[]={'&','<','>','"','\'',0xa0,0x2014,0x2013,0xab,0xbb,0xa9};
    for(unsigned i=0;i<sizeof val/sizeof *val;i++)if(br_eq(s,n[i]))return val[i];
    return 0;
}
// Unescape attributes in place. Entities supported here never grow past
// their spelling; unknown references remain literal.
static inline void br_unescape(char *s){
    int i=0,j=0;
    while(s[i]){
        if(s[i]=='&'){
            int k=i+1;while(s[k]&&s[k]!=';'&&k-i<19)k++;
            if(s[k]==';'){s[k]=0;U c=br_entity(s+i+1);s[k]=';';
                if(c){j+=encode(c<32?' ':c,s+j);i=k+1;continue;}
            }
        }
        s[j++]=s[i++];
    }s[j]=0;
}
#include "reader_css.h"
#include "reader_html.h"
#include "reader_view.h"
