// CSS is inert data. No @import, url(), external loads or CSS expressions.
#pragma once
static inline char *br_trim(char *p){
    while(br_ws(*p))p++;
    int n=len(p);while(n&&br_ws(p[n-1]))p[--n]=0;return p;
}
static inline int br_color(const char *p){
    if(*p=='#'){
        ++p;int n=len(p),v=0;if(n!=3&&n!=6)return -1;
        for(int i=0;i<n;i++){int c=br_hex(p[i]);if(c<0)return -1;v=n==3?v*256+c*17:v*16+c;}
        return v;
    }
    const char *names[]={"black","white","red","green","blue","gray","navy","teal","yellow"};
    const int rgb[]={0,0xffffff,0xff0000,0x008000,0x0000ff,0x808080,0x000080,0x008080,0xffff00};
    for(unsigned i=0;i<sizeof rgb/sizeof *rgb;i++)if(br_ieq(p,names[i]))return rgb[i];
    return -1;
}
static inline int br_px(const char *p,int hi){
    int v=0;if(!br_digit(*p))return -1;
    while(br_digit(*p)){v=min(v*10+(*p++-'0'),8192);}
    if(!br_ieq(p,"px")&&!(!*p&&v==0))return -1;
    return min(v,hi);
}
static inline BrDecl br_declarations(char *p){
    BrDecl r={0};
    while(*p){
        char *key=p;while(*p&&*p!=':'&&*p!=';')p++;
        if(!*p)break;
        if(*p==';'){p++;continue;}
        *p++=0;char *v=p;while(*p&&*p!=';')p++;
        if(*p)*p++=0;
        key=br_trim(key);v=br_trim(v);int id=-1,z=-1;
        if(br_ieq(key,"color")){id=BR_FG;z=br_color(v);}
        else if(br_ieq(key,"background-color")||br_ieq(key,"background")){id=BR_BG;z=br_color(v);}
        else if(br_ieq(key,"font-size")){id=BR_SIZE;z=br_px(v,32);if(z>=0)z=z>=24?2:1;}
        else if(br_ieq(key,"width")){id=BR_WIDTH;z=br_px(v,2048);}
        else if(br_ieq(key,"margin-left")){id=BR_LEFT;z=br_px(v,256);}
        else if(br_ieq(key,"margin-top")){id=BR_GAP;z=br_px(v,80);}
        else if(br_ieq(key,"display")){
            id=BR_DISPLAY;z=br_ieq(v,"none")?0:br_ieq(v,"inline")?1:br_ieq(v,"block")?2:-1;
        }
        if(id>=0&&z>=0){r.set|=1<<id;r.val[id]=z;}
    }
    return r;
}
static inline void br_rule_add(BrDoc *d,char *key,BrDecl r){
    key=br_trim(key);
    if(!*key||len(key)>=sizeof d->rules[0].key||!r.set||d->nrules>=256)return;
    int pr=*key=='#'?3:*key=='.'?2:br_eq(key,"*")?0:1;
    const char *q=key+(pr>=2);
    if(!*q)return;
    for(;*q&&pr;q++)if(!br_alpha(*q)&&!br_digit(*q)&&*q!='-'&&*q!='_')return;
    BR_GROW(d,rules,crules,d->nrules+1,64*1024);if(d->error)return;
    BrRule *z=&d->rules[d->nrules++];copystr(z->key,key,sizeof z->key);z->dec=r;z->priority=pr;
}
static inline void br_css(BrDoc *d,char *css){
    // Strip comments before tokenizing; unclosed comment hides the rest.
    char *a=css,*b=a;
    while(*a){
        if(a[0]=='/'&&a[1]=='*'){
            a+=2;while(*a&&!(a[0]=='*'&&a[1]=='/'))a++;
            if(*a)a+=2;
            *b++=' ';
        }else *b++=*a++;
    }
    *b=0;
    for(char *p=css;*p;){
        char *key=p;while(*p&&*p!='{'&&*p!=';')p++;
        if(!*p)break;
        if(*p==';'){p++;continue;}
        *p++=0;char *v=p;int nest=1;
        while(*p&&nest){if(*p=='{')nest++;else if(*p=='}'&&!--nest)break;p++;}
        if(!*p)break;
        *p++=0;
        if(*br_trim(key)=='@')continue;
        BrDecl dec=br_declarations(v);
        while(*key){char *end=key;while(*end&&*end!=',')end++;char *next=*end?end+1:end;
            *end=0;br_rule_add(d,key,dec);key=next;}
    }
}
static inline int br_class(const char *classes,const char *name){
    int n=len(name);
    while(*classes){
        while(br_ws(*classes))classes++;
        int i=0;while(classes[i]&&!br_ws(classes[i]))i++;
        if(i==n){int j=0;while(j<i&&classes[j]==name[j])j++;if(j==i)return 1;}
        classes+=i;
    }return 0;
}
static inline void br_apply(BrDecl dec,BrStyle *s,int *block,int *hide){
    for(int i=0;i<BR_PROP;i++)if(dec.set&(1<<i)){
        int v=dec.val[i];switch(i){
        case BR_FG:s->fg=v;break;case BR_BG:s->bg=v;break;
        case BR_LEFT:s->left=v;break;case BR_GAP:s->gap=v;break;
        case BR_WIDTH:s->width=v;break;case BR_SIZE:s->size=v;break;
        case BR_DISPLAY:*hide=!v;*block=v==2;break;
        }
    }
}
static inline void br_style(BrDoc *d,BrStyle *s,int *block,const char *tag,const char *id,
                            const char *classes,char *direct){
    int hide=0;
    // Lower specificity first, stable source order within each bucket.
    for(int p=0;p<4;p++)for(int i=0;i<d->nrules;i++){
        BrRule *r=d->rules+i;if(r->priority!=p)continue;
        if(!p||(p==1&&br_ieq(tag,r->key))||(p==2&&br_class(classes,r->key+1))||
           (p==3&&br_eq(id,r->key+1)))br_apply(r->dec,s,block,&hide);
    }
    if(direct)br_apply(br_declarations(direct),s,block,&hide);
    if(hide)s->flags|=BR_HIDDEN;
}
