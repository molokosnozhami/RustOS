#pragma once
enum { B_HTML=1,B_HEAD,B_BODY,B_TITLE,B_META,B_STYLE,B_SCRIPT,B_P,B_H1,B_H2,B_H3,B_H4,B_H5,
       B_H6,B_BR,B_B,B_STRONG,B_I,B_EM,B_UL,B_OL,B_LI,B_QUOTE,B_A,B_PRE,B_CODE,B_TABLE,
       B_TR,B_TD,B_TH,B_IMG,B_DIV,B_ARTICLE,B_SECTION,B_NAV,B_MAIN,B_HEADER,B_FOOTER,B_HR,
       B_SPAN,B_LINK,B_INPUT,B_BASE,B_AREA,B_SOURCE,B_WBR,B_TRACK,B_COL,B_EMBED,B_PARAM,
       B_TEMPLATE,B_IFRAME,B_TEXTAREA,B_BUTTON };
static inline int br_tag_id(const char *s){
    static const char *const names[]={"html","head","body","title","meta","style","script","p",
        "h1","h2","h3","h4","h5","h6","br","b","strong","i","em","ul","ol","li","blockquote",
        "a","pre","code","table","tr","td","th","img","div","article","section","nav","main",
        "header","footer","hr","span","link","input","base","area","source","wbr","track","col",
        "embed","param","template","iframe","textarea","button"};
    for(unsigned i=0;i<sizeof names/sizeof *names;i++)if(br_ieq(s,names[i]))return i+1;
    U h=5381;while(*s)h=h*33+br_low(*s++);return 1024+(h&0x3fffffff);
}
static inline void br_pop(BrDoc *d,int to){
    while(d->depth>to){
        BrFrame *f=&d->stack[--d->depth];
        if(f->block&&!(f->s.flags&BR_HIDDEN))br_break(d);
    }
}
static inline int br_ancestor(BrDoc *d,int tag,int stop1,int stop2){
    for(int i=d->depth-1;i>=0;i--){
        int k=d->stack[i].tag;if(k==tag)return i;
        if(k==stop1||k==stop2)break;
        // Implicit </p>, </a>, etc. inside hidden fallback content must not
        // pop an outer visible element and accidentally expose the fallback.
        if((d->stack[i].s.flags&BR_HIDDEN)&&
           (!i||!(d->stack[i-1].s.flags&BR_HIDDEN)))break;
    }return -1;
}
static inline void br_close_if(BrDoc *d,int tag,int stop1,int stop2){
    int i=br_ancestor(d,tag,stop1,stop2);if(i>=0)br_pop(d,i);
}
static inline BrRef br_ref(BrDoc *d,const char *s){
    return (BrRef){br_next_pos(d),br_string(d,s)};
}
static inline int br_wide(BrDoc *d){
    BR_GROW(d,wides,cwides,d->nwides+1,512*1024);if(d->error)return -1;
    int i=d->nwides++;d->wides[i]=(BrWide){0};return i;
}
static inline int br_charset_ok(const char *s){
    return !*s||br_ieq(s,"utf-8")||br_ieq(s,"utf8")||br_ieq(s,"us-ascii");
}
static inline void br_meta(BrDoc *d,char *cs,char *content){
    if(!*cs&&content){
        for(char *p=content;*p;p++){
            int i=0;while(i<8&&p[i]&&br_low(p[i])=="charset="[i])i++;
            if(i==8){cs=p+i;char *e=cs;while(*e&&!br_ws(*e)&&*e!=';')e++;*e=0;break;}
        }
    }
    if(!br_charset_ok(cs))br_fail(d,"Кодировка не поддерживается (нужен UTF-8)");
}
static inline void br_tag(BrDoc *d){
    char *p=d->token;
    while(br_ws(*p))p++;
    int close_tag=*p=='/';if(close_tag)p++;
    if(!br_alpha(*p))return;
    char *tag=p;
    while(br_alpha(*p)||br_digit(*p)||*p==':'||*p=='-'||*p=='_')p++;
    int self=*p=='/';if(*p)*p++=0;
    int k=br_tag_id(tag);
    if(close_tag){
        // An explicit end tag can also close unclosed hidden descendants.
        for(int i=d->depth-1;i>=0;i--)if(d->stack[i].tag==k){br_pop(d,i);break;}
        return;
    }
    char *id="",*name="",*classes="",*direct=0,*href=0,*src=0,*alt="",*cs="",*content=0;
    while(*p&&!d->skiptag){
        while(br_ws(*p))p++;
        if(!*p)break;
        if(*p=='/'){self=1;p++;continue;}
        char *key=p;while(*p&&!br_ws(*p)&&*p!='='&&*p!='/')p++;
        char *e=p;while(br_ws(*p))p++;
        int equal=*p=='=';if(equal)p++;
        if(!equal&&p==e&&*p){if(*p=='/')self=1;p++;}
        *e=0;
        if(!equal)continue;
        while(br_ws(*p))p++;
        int q=*p=='\''||*p=='"'?*p++:0;
        char *v=p;while(*p&&(q?*p!=q:!br_ws(*p)))p++;
        if(*p)*p++=0;
        br_unescape(v);
        if(br_ieq(key,"id"))id=v;
        else if(br_ieq(key,"name"))name=v;
        else if(br_ieq(key,"class"))classes=v;
        else if(br_ieq(key,"style"))direct=v;
        else if(br_ieq(key,"href"))href=v;
        else if(br_ieq(key,"src"))src=v;
        else if(br_ieq(key,"alt"))alt=v;
        else if(br_ieq(key,"charset"))cs=v;
        else if(br_ieq(key,"content"))content=v;
    }
    if(k==B_SCRIPT||k==B_STYLE||k==B_TITLE){
        d->raw=k;d->match=d->rawend=0;
        if(k==B_STYLE)d->nsheet=d->skipcss=0;
        if(k==B_TITLE)d->ntit=0;
        if(k==B_SCRIPT)d->script=1;
        return;
    }
    if(k==B_META){br_meta(d,cs,content);return;}
    int block=k==B_BODY||k==B_P||(k>=B_H1&&k<=B_H6)||k==B_LI||k==B_QUOTE||
              k==B_PRE||k==B_TABLE||k==B_TR||k==B_OL||k==B_UL||(k>=B_DIV&&k<=B_HR)||k==B_IMG;
    if(block){
        br_close_if(d,B_HEAD,B_TEMPLATE,B_IFRAME);
        if(k!=B_IMG){
            br_close_if(d,B_P,0,0);
            for(int i=d->depth-1;i>=0;i--){
                int parent=d->stack[i].tag;
                if(parent>=B_H1&&parent<=B_H6){br_pop(d,i);break;}
                if(d->stack[i].block||(d->stack[i].s.flags&BR_HIDDEN))break;
            }
        }
    }
    if(k==B_LI)br_close_if(d,B_LI,B_UL,B_OL);
    if(k==B_TR)br_close_if(d,B_TR,B_TABLE,0);
    if(k==B_TD||k==B_TH){
        br_close_if(d,B_TD,B_TR,B_TABLE);br_close_if(d,B_TH,B_TR,B_TABLE);
    }
    if(k==B_A)br_close_if(d,B_A,0,0);
    BrStyle s=br_cur(d);
    if(k==B_HEAD||k==B_TEMPLATE||k==B_IFRAME||k==B_TEXTAREA||k==B_BUTTON)s.flags|=BR_HIDDEN;
    if(k>=B_H1&&k<=B_H6){s.flags|=BR_HEAD|BR_BOLD;s.size=k==B_H1?2:1;s.fg=BR_ACCENT;s.gap=10;}
    if(k==B_P)s.gap=5;
    if(k==B_B||k==B_STRONG||k==B_TH)s.flags|=BR_BOLD;
    if(k==B_I||k==B_EM)s.flags|=BR_EM;
    if(k==B_QUOTE){s.flags|=BR_QUOTE;s.left=min(s.left+16,240);}
    if(k==B_UL||k==B_OL)s.left=min(s.left+12,240);
    if(k==B_A&&href)s.fg=BR_LINK;
    if(k==B_PRE||k==B_CODE){s.flags|=BR_CODE;s.bg=BR_PANEL;if(k==B_PRE)s.flags|=BR_PRE;}
    if(k==B_TABLE){s.flags|=BR_TABLE;s.bg=BR_PANEL;}
    br_style(d,&s,&block,tag,id,classes,direct);
    // Replaced and independently scrollable items need their own line.
    if(k==B_IMG||k==B_PRE||k==B_TABLE)block=1;
    int hide=s.flags&BR_HIDDEN;
    if(!hide){
        if(block)br_break(d);
        if(k==B_PRE||k==B_TABLE){s.wide=br_wide(d);if(d->error)return;}
        if(!*id&&k==B_A)id=name;
        if(*id){
            BR_GROW(d,ids,cids,d->nids+1,256*1024);if(d->error)return;
            d->ids[d->nids]=br_ref(d,id);if(d->error)return;
            d->nids++;
        }
        if(k==B_A&&href){
            BR_GROW(d,links,clinks,d->nlinks+1,512*1024);if(d->error)return;
            d->links[d->nlinks]=br_ref(d,href);if(d->error)return;
            s.link=d->nlinks++;
        }
        if(k==B_HR||k==B_BR){if(k==B_BR){d->pending=d->space=0;br_put(d,'\n',s);}return;}
        if(k==B_TD||k==B_TH){
            int i=br_ancestor(d,B_TR,B_TABLE,0);
            if(i>=0&&d->stack[i].count++){
                // A leading empty cell must start on this row, not the last.
                d->space=0;br_flushbreak(d,s);br_put(d,'\t',s);
            }
        }
        if(k==B_LI){
            int i=br_ancestor(d,B_OL,B_UL,0);br_flushbreak(d,s);
            if(i>=0){
                char b[24];const char *v=dec(b+24,++d->stack[i].count);
                while(*v)br_put(d,*v++,s);
                br_put(d,'.',s);
            }else br_put(d,'-',s);
            d->space=1;
        }
        if(k==B_IMG){
            if(src&&*src){
                BR_GROW(d,images,cimages,d->nimages+1,256*1024);if(d->error)return;
                d->images[d->nimages]=(BrImage){.src=br_ref(d,src)};if(d->error)return;
                s.img=d->nimages++;
            }
            s.flags|=BR_EM;if(!*br_trim(alt))alt="[Изображение]";
            while(*alt)br_byte(d,(unsigned char)*alt++,s);
            if(d->utf){br_cp(d,0xfffd,s);d->utf=0;}
            br_break(d);return;
        }
    }
    if(k==B_IMG||k==B_BR||k==B_HR||k==B_META||(k>=B_LINK&&k<=B_PARAM)||self)return;
    if(d->depth>=96){br_fail(d,"Слишком глубокая вложенность HTML");return;}
    BR_GROW(d,stack,cstack,d->depth+1,16*1024);if(d->error)return;
    d->stack[d->depth++]=(BrFrame){s,k,block,0};
}
static inline void br_raw_byte(BrDoc *d,int c){
    if(d->raw==B_STYLE&&!d->skipcss){
        if(d->nsheet>=8192){d->skipcss=1;return;}
        BR_GROW(d,sheet,csheet,d->nsheet+2,16384);if(d->error)return;
        d->sheet[d->nsheet++]=c;
    }else if(d->raw==B_TITLE&&d->ntit<124)d->title[d->ntit++]=c<32?' ':c;
}
static inline void br_raw(BrDoc *d,int c){
    const char *target=d->raw==B_SCRIPT?"</script":d->raw==B_TITLE?"</title":"</style";
    if(d->rawend){
        if(c=='>'){
            if(d->raw==B_STYLE&&d->sheet&&!d->skipcss){d->sheet[d->nsheet]=0;br_css(d,d->sheet);}
            if(d->raw==B_TITLE){d->title[d->ntit]=0;br_unescape(d->title);}
            d->raw=d->rawend=d->match=0;
        }
        return;
    }
    if(d->match&&!target[d->match]&&(br_ws(c)||c=='>'||c=='/')){
        d->rawend=1;if(c=='>')br_raw(d,c);return;
    }
    if(target[d->match]&&br_low(c)==target[d->match]){d->match++;return;}
    for(int i=0;i<d->match;i++)br_raw_byte(d,target[i]);
    d->match=c=='<';if(!d->match)br_raw_byte(d,c);
}
static inline void br_literal_entity(BrDoc *d,BrStyle s){
    br_byte(d,'&',s);
    for(int i=0;i<d->nent;i++)br_byte(d,d->entity[i],s);
    d->nent=0;d->state=0;
}
static inline int br_feed(BrDoc *d,const void *buf,int n,int final){
    const unsigned char *data=buf;
    for(int i=0;i<n&&!d->error;i++){
        int c=data[i];if(d->plain){br_byte(d,c,br_default());continue;}
        if(d->raw){br_raw(d,c);continue;}
        if(d->state==3){ // Comments survive arbitrary fragmentation.
            if(c=='>'&&d->comment>=2)d->state=d->comment=0;
            else d->comment=c=='-'?min(2,d->comment+1):0;
            continue;
        }
        if(d->state==1){
            if(!d->ntok&&!(br_alpha(c)||c=='/'||c=='!'||c=='?')){
                d->state=0;br_byte(d,'<',br_cur(d));i--;continue;
            }
            if(c=='>'&&!d->quote){
                d->token[d->ntok]=0;d->state=0;br_tag(d);continue;
            }
            if(!d->quote&&(c=='"'||c=='\''))d->quote=c;
            else if(c==d->quote)d->quote=0;
            if(d->ntok<(int)sizeof d->token-1)d->token[d->ntok++]=c?c:' ';
            else d->skiptag=1;
            if(d->ntok==3&&d->token[0]=='!'&&d->token[1]=='-'&&d->token[2]=='-'){
                d->state=3;d->comment=0;
            }continue;
        }
        BrStyle s=br_cur(d);
        if(d->state==2){
            if(c==';'){
                d->entity[d->nent]=0;U v=br_entity(d->entity);
                if(v){br_cp(d,v,s);d->state=d->nent=0;}
                else{br_literal_entity(d,s);br_byte(d,';',s);}
                continue;
            }
            if((br_alpha(c)||br_digit(c)||c=='#')&&d->nent<18){d->entity[d->nent++]=c;continue;}
            br_literal_entity(d,s);
        }
        if(c=='<'||c=='&'){
            if(d->utf){br_cp(d,0xfffd,s);d->utf=0;}
            d->state=c=='<'?1:2;d->ntok=d->quote=d->skiptag=d->nent=0;
        }else br_byte(d,c,s);
    }
    if(final&&!d->error){
        BrStyle s=br_cur(d);
        if(d->state==2)br_literal_entity(d,s);
        if(d->state==1&&!d->ntok)br_byte(d,'<',s);
        if(d->utf){br_cp(d,0xfffd,s);d->utf=0;}
        d->state=0;
    }
    return !d->error;
}
