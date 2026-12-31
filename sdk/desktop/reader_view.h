#pragma once
static inline int br_run(BrDoc *d,int pos){
    int l=0,r=d->nruns;while(l+1<r){int m=(l+r)/2;if(d->runs[m].pos<=pos)l=m;else r=m;}return l;
}
static inline int br_scale(BrDoc *d,BrStyle s){
    return clamp((d->reader?((s.flags&BR_HEAD)&&s.size>1?2:1):s.size)*d->zoom,1,4);
}
static inline int br_advance(BrDoc *d,BrStyle s,U c,int px,int *col){
    int cw=8*br_scale(d,s);
    if(c=='\t'){
        if((s.flags&BR_TABLE)&&s.wide>=0&&*col<16){
            BrWide *w=d->wides+s.wide;int right=0;
            for(int i=0;i<=*col;i++)right+=w->cols[i]*d->zoom+16;
            (*col)++;return max(cw,right-px);
        }
        return 4*cw-px%(4*cw);
    }return cw;
}
static inline int br_line_pos(BrDoc *d,int pos){
    int l=0,r=d->nlines;while(l+1<r){int m=(l+r)/2;if(d->lines[m].a<=pos)l=m;else r=m;}return l;
}
static inline int br_line_y(BrDoc *d,int y){
    int l=0,r=d->nlines;while(l+1<r){int m=(l+r)/2;if(d->lines[m].y<=y)l=m;else r=m;}return l;
}
static inline int br_pos_at_y(BrDoc *d,int y){return d->nlines?d->lines[br_line_y(d,y)].a:0;}
static inline int br_y_at_pos(BrDoc *d,int pos){return d->nlines?d->lines[br_line_pos(d,pos)].y:0;}
static inline int br_anchor(BrDoc *d,const char *id){
    if(!id||!*id)return 0;
    for(int i=0;i<d->nids;i++)if(br_eq(d->ids[i].name,id))return min(d->len,d->ids[i].pos);
    return -1;
}
static inline const char *br_href(BrDoc *d,int i){return i>=0&&i<d->nlinks?d->links[i].name:"";}
static inline int br_link_pos(BrDoc *d,int i){return i>=0&&i<d->nlinks?min(d->len,d->links[i].pos):0;}
static inline const char *br_src(BrDoc *d,int i){return i>=0&&i<d->nimages?d->images[i].src.name:"";}
static inline void br_image_size(BrDoc *d,int i,int w,int h){
    if(i<0||i>=d->nimages||w<0||h<0||w>8192||h>8192)return;
    BrImage *im=d->images+i;if(im->w==w&&im->h==h)return;
    im->w=w;im->h=h;d->invalid=min(d->invalid,im->src.pos);
}
static inline int br_indent(BrDoc *d,BrStyle s){
    int left=d->reader?((s.flags&BR_QUOTE)?16:0):s.left;
    return min(d->width/3,10+left+(s.wide>=0?4:0));
}
static inline int br_iwidth(BrDoc *d,BrStyle s){
    int available=max(1,d->width-br_indent(d,s)-8);
    if(!d->reader&&s.width)available=min(available,s.width);
    return min(d->images[s.img].w,available);
}
static inline int br_iheight(BrDoc *d,BrStyle s){
    BrImage *im=d->images+s.img;
    return im->w&&im->h?max(1,(int)((int64_t)br_iwidth(d,s)*im->h/im->w)):0;
}
// Reflow only the appended tail unless width, zoom, palette mode or decoded
// image size changed. No document-height bitmap; one compact entry per line.
static inline int br_layout(BrDoc *d,int width,int reader,int zoom){
    width=clamp(width,1,4096);zoom=clamp(zoom,1,2);
    int reset=d->laid<0||d->width!=width||d->reader!=reader||d->zoom!=zoom;
    d->width=width;d->reader=reader;d->zoom=zoom;
    if(!reset&&d->len==d->laid&&d->invalid==2147483647)return !d->error;
    if(d->error)return 0;
    BrLine resume={0};
    if(reset){
        d->nlines=d->nmarks=0;
        for(int i=0;i<d->nwides;i++)d->wides[i].width=0;
    }else if(d->nlines){
        int i=br_line_pos(d,min(d->invalid,d->laid));
        d->nmarks=d->lines[i].mark;d->nlines=i;
        // A very long, still downloading code line has no wrap points. Keep
        // its measured prefix; at most 256 old glyphs need to be revisited.
        if(d->invalid==2147483647&&d->lines[i].b==d->laid&&d->lines[i].nmark)
            resume=d->lines[i];
    }
    int at=0,y=6;
    if(d->nlines){
        BrLine *last=&d->lines[d->nlines-1];
        at=last->b;y=last->y+last->h;
        if(at<d->len&&d->text[at]=='\n')at++;
    }
    while(at<d->len){
        int ri=br_run(d,at),p=at,px=0,end=-1,col=0,bx=0,bh=0,chars=0;
        BrStyle first=d->runs[ri].s;
        int left=br_indent(d,first),avail=max(8,d->width-left-8);
        if(first.width&&!d->reader)avail=min(avail,first.width);
        int h=16*br_scale(d,first)+4;
        if((!at||d->text[at-1]=='\n')&&first.gap)y+=d->reader?4:first.gap;
        int mark=d->nmarks;
        if(resume.nmark){
            d->nmarks=resume.mark+resume.nmark-1;
            p=d->marks[d->nmarks].pos;px=d->marks[d->nmarks].x;
            ri=br_run(d,p);h=resume.h;resume.nmark=0;
        }
        while(p<d->len&&d->text[p]!='\n'){
            while(ri+1<d->nruns&&d->runs[ri+1].pos<=p)ri++;
            BrStyle s=d->runs[ri].s;
            const char *q=d->text+p;U c=rune(&q);int a=br_advance(d,s,c,px,&col);
            if(p>at&&px+a>avail&&first.wide<0&&!(first.img>=0&&br_iheight(d,first))){
                if(end>at){p=end;px=bx;h=bh;}break;
            }
            if(first.wide>=0&&!(first.flags&BR_TABLE)&&!(chars++%256)){
                BR_GROW(d,marks,cmarks,d->nmarks+1,512*1024);if(d->error)return 0;
                d->marks[d->nmarks++]=(struct BrMark){p,px};
            }
            h=max(h,16*br_scale(d,s)+4);px+=a;p=q-d->text;
            if(c==' '||c=='\t'){end=p;bx=px;bh=h;}
        }
        if(first.img>=0)h=max(h,br_iheight(d,first)+4);
        BR_GROW(d,lines,clines,d->nlines+1,4*1024*1024);if(d->error)return 0;
        d->lines[d->nlines++]=(BrLine){at,p,y,h,left,px,first.wide,mark,d->nmarks-mark};
        if(first.wide>=0)d->wides[first.wide].width=max(d->wides[first.wide].width,px);
        y+=h;at=p;if(at<d->len&&d->text[at]=='\n')at++;
    }
    d->height=y+8;d->invalid=2147483647;d->laid=d->len;return 1;
}
static inline int br_image_box(BrDoc *d,int i,int *x,int *y,int *w,int *h){
    if(i<0||i>=d->nimages||!d->nlines||!d->nruns)return 0;
    int pos=d->images[i].src.pos;
    if(pos>=d->len)return 0;
    BrStyle s=d->runs[br_run(d,pos)].s;if(s.img!=i)return 0;
    BrLine *l=&d->lines[br_line_pos(d,pos)];
    *x=l->x;*y=l->y;*w=br_iwidth(d,s);*h=br_iheight(d,s);
    if(!*w||!*h){*w=max(1,d->width-*x-8);*h=l->h;}return 1;
}
static inline int br_right(BrDoc *d,BrLine *l){
    BrStyle s=d->runs[br_run(d,l->a)].s;
    int right=max(l->x,d->width-4);
    return s.width&&!d->reader?min(right,l->x+s.width):right;
}
static inline int br_pan_max(BrDoc *d,BrLine *l){
    BrWide *w=d->wides+l->wide;int sum=0;
    // Columns can widen after older rows have been laid out. Even an empty
    // column needs its separator; include those advances in the pan range.
    for(int i=0;i<16&&i<=w->ncol;i++)sum+=w->cols[i]*d->zoom+16*(i<w->ncol);
    return max(0,max(w->width,sum)-(br_right(d,l)-l->x)+4);
}
static inline int br_offset(BrDoc *d,BrLine *l){
    if(l->wide<0)return 0;
    return min(d->wides[l->wide].pan,br_pan_max(d,l));
}
static inline int br_pan(BrDoc *d,int y,int dx){
    if(!d->nlines)return 0;
    BrLine *l=&d->lines[br_line_y(d,y)];if(l->wide<0)return 0;
    BrWide *w=d->wides+l->wide;int old=br_offset(d,l);
    w->pan=clamp(old+dx,0,br_pan_max(d,l));return old!=w->pan;
}
static inline U br_fold(U c){
    if(c>=0x410&&c<=0x42f)return c+32;
    if(c==0x401)return 0x451;
    return c<128?(U)br_low(c):c;
}
// The address/search editor accepts 127 bytes. KMP avoids repeated probing
// of almost-matching prefixes on a slow CPU; EN/RU folding preserves UTF-8
// byte length, so matches point directly into the copyable document.
static inline int br_find(BrDoc *d,const char *q,int start,int reverse){
    if(!d->len||!q||!*q)return -1;
    unsigned char pattern[136],failure[136];
    int m=0;
    while(*q){
        if(m>127)return -1;
        m+=encode(br_fold(rune(&q)),(char *)pattern+m);
    }
    failure[0]=0;
    for(int i=1,j=0;i<m;i++){
        while(j&&pattern[i]!=pattern[j])j=failure[j-1];
        if(pattern[i]==pattern[j])j++;
        failure[i]=j;
    }
    if(start<0||start>=d->len)start=reverse?d->len-1:0;
    int match=0,wrapped=-1,before=-1;
    for(const char *p=d->text;*p;){
        char b[4];int pos=p-d->text,n=encode(br_fold(rune(&p)),b);
        for(int i=0;i<n;i++){
            int c=(unsigned char)b[i];
            while(match&&c!=pattern[match])match=failure[match-1];
            if(c==pattern[match])match++;
            if(match==m){
                int hit=pos+i+1-m;
                if(!reverse&&hit>=start)return hit;
                if(reverse&&hit<=start)before=hit;
                if(reverse||wrapped<0)wrapped=hit;
                match=failure[match-1];
            }
        }
        if(reverse&&before>=0&&(int)(p-d->text)>start+m)return before;
    }
    return before>=0?before:wrapped;
}
static inline int br_line_mark(BrDoc *d,BrLine *l,int pixel,int *px){
    *px=0;if(!l->nmark)return l->a;
    int a=l->mark,b=a+l->nmark;
    while(a+1<b){int m=(a+b)/2;if(d->marks[m].x<=pixel)a=m;else b=m;}
    *px=d->marks[a].x;return d->marks[a].pos;
}
// Search, link navigation and keyboard selection use byte positions, not
// mouse coordinates. Reveal the target without moving neighboring blocks.
static inline void br_reveal(BrDoc *d,int pos){
    if(!d->nlines)return;
    BrLine *l=&d->lines[br_line_pos(d,pos)];
    if(l->wide<0)return;
    int a=l->mark,b=a+l->nmark,p=l->a,px=0,col=0;
    if(a<b){
        while(a+1<b){int m=(a+b)/2;if(d->marks[m].pos<=pos)a=m;else b=m;}
        p=d->marks[a].pos;px=d->marks[a].x;
    }
    int ri=br_run(d,p),cw=1;
    while(p<l->b){
        while(ri+1<d->nruns&&d->runs[ri+1].pos<=p)ri++;
        const char *q=d->text+p;
        cw=br_advance(d,d->runs[ri].s,rune(&q),px,&col);
        if(p>=pos)break;
        px+=cw;p=q-d->text;
    }
    int pan=br_offset(d,l),span=br_right(d,l)-l->x;
    if(px<pan||px+cw>pan+span)
        d->wides[l->wide].pan=clamp(px-span/4,0,br_pan_max(d,l));
}
static inline int br_pick(BrDoc *d,int x,int y,int link){
    if(!d->nlines)return link?-1:0;
    BrLine *l=&d->lines[br_line_y(d,y)];
    if(y>=l->y+l->h&&l==&d->lines[d->nlines-1])return link?-1:d->len;
    if(link&&(x<l->x||x>=br_right(d,l)||y<l->y||y>=l->y+l->h))return -1;
    if(link){
        BrStyle first=d->runs[br_run(d,l->a)].s;
        if(first.img>=0&&br_iheight(d,first))
            return x<l->x+br_iwidth(d,first)&&y<l->y+br_iheight(d,first)?first.link:-1;
    }
    if(x<l->x&&l->wide<0)return l->a;
    x=x-l->x+br_offset(d,l);
    int px=0,p=br_line_mark(d,l,x,&px),col=0,ri=br_run(d,p);
    while(p<l->b){
        while(ri+1<d->nruns&&d->runs[ri+1].pos<=p)ri++;
        BrStyle s=d->runs[ri].s;const char *q=d->text+p;
        U c=rune(&q);int a=br_advance(d,s,c,px,&col);
        if(x<px+a)return link?s.link:x<px+(a+1)/2?p:(int)(q-d->text);
        px+=a;p=q-d->text;
    }return link?-1:l->b;
}
static inline int br_hit(BrDoc *d,int x,int y){return br_pick(d,x,y,0);}
static inline int br_link_at(BrDoc *d,int x,int y){return br_pick(d,x,y,1);}
static inline U br_ink(int c,U fallback){
    return c==BR_LINK||c==BR_ACCENT?t.accent:c==BR_PANEL?t.bar:c<0?fallback:(U)c;
}
static inline void br_rect(int x,int y,int w,int h,int left,int top,int right,int bottom,U c){
    int a=max(x,left),b=max(y,top);
    if(a<right&&b<bottom)fill(a,b,min(x+w,right)-a,min(y+h,bottom)-b,c);
}
static inline void br_glyph(int x,int y,U ch,U color,int scale,int bits,int left,int top,int right,int bottom){
    if(ch=='\t'||ch==0xa0||ch==' ')return;
    if(scale==1&&!(bits&(BR_BOLD|BR_EM))&&x>=left&&x+8<=right&&y>=top&&y+16<=bottom){
        glyph(x,y,ch,color);return;
    }
    int k=glyph_index12(ch);
    for(int j=0;j<16;j++)for(int i=0;i<8;i++){
        int a=(glyphs[k][j*4+i/2]>>(4*(i&1)))&15;if(!a)continue;
        int sx=x+i*scale+((bits&BR_EM)?(12-j)/5:0),sy=y+j*scale;
        for(int v=max(top,sy);v<min(bottom,sy+scale);v++)
            for(int u=max(left,sx);u<min(right,sx+scale+!!(bits&BR_BOLD));u++){
                U *p=canvas+v*W+u;*p=a==15?color:blend(*p,color,a);
            }
    }
}
// Only document pixels are touched, even when scrolled through a 4x glyph.
static inline void br_draw(BrDoc *d,int top,int bottom,int sy,int selA,int selB,int focusLink){
    top=clamp(top,0,H);bottom=clamp(bottom,top,H);int right=min(W,d->width);
    fill(0,top,right,bottom-top,t.bg);
    if(!d->nlines||top==bottom)return;
    if(selA>selB){int v=selA;selA=selB;selB=v;}
    for(int i=br_line_y(d,sy);i<d->nlines;i++){
        BrLine *l=d->lines+i;int y=top+l->y-sy;if(y>=bottom)break;
        if(y+l->h<=top)continue;
        int left=l->x,limit=min(right,br_right(d,l));
        BrStyle first=d->runs[br_run(d,l->a)].s;
        if(l->wide>=0||(!d->reader&&first.bg!=BR_BODY))
            br_rect(left-3,y,limit-left+3,l->h,0,top,right,bottom,
                    br_ink(d->reader?BR_PANEL:first.bg,t.bar));
        if(first.flags&BR_QUOTE)br_rect(left-6,y,2,l->h,0,top,right,bottom,t.accent);
        // The controller composites the bitmap after this clipped text pass.
        // Do not leak the tail of a long alt string beside a short image.
        if(first.img>=0&&br_iheight(d,first))continue;
        int pan=br_offset(d,l),px=0,col=0;
        int p=br_line_mark(d,l,pan,&px),ri=br_run(d,p);
        while(p<l->b&&left+px-pan<limit){
            while(ri+1<d->nruns&&d->runs[ri+1].pos<=p)ri++;
            BrStyle s=d->runs[ri].s;int x=left+px-pan;
            const char *q=d->text+p;U c=rune(&q);int a=br_advance(d,s,c,px,&col),sc=br_scale(d,s);
            if(x+a>left){
                int selected=p>=selA&&p<selB,focused=focusLink>=0&&s.link==focusLink;
                U fg=selected?t.ink:br_ink(d->reader?(s.link>=0?BR_LINK:(s.flags&BR_HEAD)?BR_ACCENT:BR_BODY):s.fg,t.text);
                if(selected||focused||(!d->reader&&s.bg!=BR_BODY))
                    br_rect(x,y,a,l->h,left,top,limit,bottom,selected?t.accent:focused?t.sel:br_ink(s.bg,t.bar));
                br_glyph(x,y+1,c,fg,sc,s.flags,left,top,limit,bottom);
                if(s.link>=0)br_rect(x,y+16*sc,a,1,left,top,limit,bottom,fg);
                if((s.flags&BR_TABLE)&&c=='\t')br_rect(x+a-8,y,1,l->h,left,top,limit,bottom,t.line);
            }
            p=q-d->text;px+=a;
        }
    }
}
