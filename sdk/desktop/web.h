// Native reader controller. Requests, parser and navigation state are per tab.
// Only transport framing and explicitly authorized GUI operations live here.
#include "brheap.h"
#include "url12.h"
#include "help12.h"
#include "reader.h"
#include "bookmark12.h"
#include "raster12.h"
enum { BROWSE, ADDRESS, FIND, BOOKS };
enum { WEB_OK, WEB_BINARY = 100, WEB_ENCODING, WEB_MARKUP };
typedef struct Place Place;
struct Place { Place *prev, *next; int pos; char url[]; };
typedef struct Tab Tab;
struct Tab {
    Tab *prev, *next;
    Place *here;
    BrDoc doc;
    int y, wide, mode, reader, zoom, focuslink, dragging, clicklink, sel, end;
    int needs_layout, restore, pending_anchor, reselect, cache_lost;
    int pid, fd, local, phase, exited, child_error, used, code, ignored;
    int verified, saving, choose, first_log, ready_log, scroll_log;
    uint64_t bytes, expected, began, nextpaint, scroll_at;
    DlFrame frame;
    unsigned char chunk[DL_MAX_CHUNK];
    char transfer[DL_MAX_TEXT], address[DL_MAX_TEXT], edit[DL_MAX_TEXT], mime[128], notice[192], query[128];
    int image, image_on, bookline;
};
static Tab *b_head, *tab, *b_worker, *b_save;
static char b_local[DL_MAX_TEXT], b_local_path[512], *b_marks;
static int b_count, b_diag, b_image_ready;
static Download b_spool;
static const char *b_home="help:index.html";
#define TOP12 67
static int b_detail(void) { return tab && tab->mode!=FIND && (b_diag || tab->saving); }
static int b_top(void) { return TOP12 + (tab && tab->mode==FIND ? 28 : 0) + (b_detail() ? 25 : 0); }
static int b_bottom(void) { return H-23; }
static int b_slot(void) {
    int count=max(1,min(b_count,(W-62)/112));
    return min(165,max(1,(W-62)/count));
}
static void b_status(Tab *p,const char *s) {
    copystr(p->notice,s,sizeof p->notice); if(p==tab) dirty=1;
}
static void b_logval(const char *s,uint64_t val,const char *suffix) {
    char linebuf[160]; size_t n=len(s);
    if(n+32+len(suffix)>=sizeof linebuf) return;
    copystr(linebuf,s,sizeof linebuf);
    n+=decimal(linebuf+n,val);
    copystr(linebuf+n,suffix,sizeof linebuf-n);
    print(linebuf);
}
static const char *web_error(int r) {
    switch (r) {
    case DL_NETWORK: return "Нет сети или соединения";
    case DL_DNS: return "Ошибка DNS";
    case DL_URL: return "Проверьте адрес";
    case DL_HTTP: return "Ошибка протокола HTTP";
    case DL_TLS: return "Ошибка протокола TLS";
    case DL_CLOCK: return "Проверьте время UTC";
    case DL_RANDOM: return "Нет источника энтропии";
    case DL_ROOTS: return "Нет доверенных корней";
    case DL_NAME: return "Сертификат другого узла";
    case DL_DATE: return "Сертификат просрочен";
    case DL_FUTURE: return "Сертификат ещё не действует";
    case DL_CHAIN: return "Сертификат не проверен";
    case DL_DOWNGRADE: return "HTTPS -> HTTP запрещён";
    case DL_MEMORY: return "Недостаточно памяти";
    case DL_LOOP: return "Цикл переходов";
    case DL_SCHEME: return "Схема запрещена";
    case DL_LIMIT: return "Слишком много переходов";
    case DL_TIMEOUT: return "Истекло время ожидания";
    case -EACCES: return "Доступ запрещён";
    case -EBUSY: return "Файл занят или изменён";
    case -EIO: return "Ошибка диска";
    case -EUNCONFIRMED: return "Запись не подтверждена. Перезагрузите";
    default: return "Соединение оборвано";
    }
}
static char *b_hash(char *s) { while(*s && *s!='#') s++; return s; }
static int b_same(const char *a,const char *b) {
    while(*a && *a!='#' && *a==*b) { a++; b++; }
    return (!*a||*a=='#')&&(!*b||*b=='#');
}
static int b_remote(const char *s){return starts(s,"http://") || starts(s,"https://");}
// -1 means no saved position; byte 0 is a real position, even on a URL
// containing a fragment (a reader may have scrolled back to the top).
static void b_keep(Tab *p) {
    if(p->here && !p->cache_lost && p->restore<0 && !p->pending_anchor && p->doc.len)
        p->here->pos=br_pos_at_y(&p->doc,p->y);
}
static Place *b_place(const char *url) {
    size_t n=len(url);
    Place *h=br_alloc(sizeof *h+n+1);
    if(h) { h->prev=h->next=0; h->pos=-1; copystr(h->url,url,n+1); }
    return h;
}
static void b_forget(Place *h,int forward) {
    while(h) { Place *next=forward?h->next:h->prev; br_free(h); h=next; }
}
static void b_end(Tab *p,int r) {
    if(p->pid && !p->exited) { group(p->pid,4); observe(p->pid,0); }
    if(p->fd>=0) close(p->fd);
    if(p->local>=0) close(p->local);
    if(!r && p->saving) {
        r=download_flush(&b_spool);
        if(!r) r=gui(62,1,0,0,0);
    }
    if(r && (p->saving || p->choose)) {
        if(p->saving) download_discard();
        gui(62,2,0,0,0);
    }
    if(!r && !p->saving && !p->ignored && !br_feed(&p->doc,"",0,1))
        r=WEB_MARKUP;
    if(r)p->pending_anchor=0;
    if(r==1) {
        b_status(p,"Остановлено"); print("HTTP window: cancelled\n");
    } else if(r) {
        b_status(p,r==WEB_MARKUP?(p->doc.error?p->doc.error:"Документ слишком велик"):
                   r==-ENOSPC?"Недостаточно места":r==-ENOMEM?"Недостаточно памяти":web_error(r));
        b_logval("HTTP window: error ",r<0?-r:r,"\n");
    } else {
        b_status(p,p->saving?"Файл сохранён":p->ignored==WEB_ENCODING?
            "Кодировка не поддерживается (нужен UTF-8)":p->ignored?
            "Тип не отображается. Ctrl+S: сохранить":p->doc.script?
            "Режим чтения: JavaScript не выполняется":"");
        if(p->phase==4) b_logval(p->saving?"HTTP window: saved ":"HTTP window: received ",p->bytes," bytes\n");
        if(!p->saving)p->ready_log=1;
    }
    if(b_save==p) b_save=0;
    p->fd=p->local=-1; p->pid=p->saving=p->choose=0;
    p->needs_layout=1;
}
static void b_stop(Tab *p) {
    if(p && (p->pid || p->local>=0 || p->choose)) b_end(p,1);
}
static void b_image_drop(void) {
    raster12_clear();
    if(tab && b_image_ready && tab->image>=0) {
        if(tab->y && tab->restore<0 && !tab->pending_anchor)
            tab->restore=br_pos_at_y(&tab->doc,tab->y);
        br_image_size(&tab->doc,tab->image,0,0);
        tab->needs_layout=1;
    }
    b_image_ready=0;
    if(tab) tab->image=-1;
}
static int b_busy(Tab *p) {
    return p->pid || p->choose || p->local>=0 || (p==tab && ra12.busy);
}
static void b_cancel(Tab *p) {
    if(!b_busy(p))return;
    // Do not immediately launch another image on the next repaint.
    if(p==tab && (ra12.busy || (p->image_on && !p->saving && !p->choose))) {
        b_image_drop();p->image_on=0;
        b_status(p,"Изображения остановлены. F7: включить");
    }
    b_stop(p);
}
static int br_reclaim(void) {
    if(b_image_ready || ra12.busy) {
        b_image_drop();
        if(tab){tab->image_on=0;b_status(tab,"Мало памяти. Изображения выключены");}
        return 1;
    }
    for(Tab *p=b_head;p;p=p->next) {
        if(p==tab || p==b_worker || !p->doc.len || p->cache_lost || b_busy(p)) continue;
        b_keep(p); br_drop(&p->doc); br_init(&p->doc,0);
        print("Browser: dropped inactive\n"); p->cache_lost=1; p->restore=p->here?p->here->pos:-1;
        p->needs_layout=0;p->focuslink=-1;p->sel=p->end=0;
        b_status(p,b_remote(p->address)?"Страница выгружена. Ctrl+R: загрузить из сети":"Страница выгружена. Ctrl+R: открыть");
        return 1;
    }
    return 0;
}
static int b_feed(Tab *p,const void *data,int n) {
    if(p->ignored) return 0;
    if(!br_feed(&p->doc,data,n,0)) return WEB_MARKUP;
    p->needs_layout=1;
    if(p==tab && (!p->first_log || (uint64_t)time_ms()>=p->nextpaint)){
        dirty=1; p->nextpaint=time_ms()+90;
    }
    return 0;
}
static int b_mime(Tab *p) {
    char lower[128]; int i=0;
    for(;p->mime[i] && i<127;i++) {
        char c=p->mime[i]; lower[i]=c>='A'&&c<='Z'?c+32:c;
    }
    lower[i]=0;
    char *param=lower;
    while(*param && *param!=';' && *param!=' ') param++;
    if(*param) *param++=0;
    int plain=eq(lower,"text/plain");
    if(!plain && !eq(lower,"text/html") && !eq(lower,"application/xhtml+xml")) return WEB_BINARY;
    while(*param) {
        if(starts(param,"charset")) {
            param+=7; while(*param==' ') param++;
            if(*param=='=') { param++; while(*param==' ' || *param=='"' || *param=='\'') param++;
                int n=0; while(param[n] && param[n]!=';'&&param[n]!=' '&&param[n]!='"'&&param[n]!='\'')n++;
                param[n]=0;
                if(!eq(param,"utf-8")&&!eq(param,"utf8")&&!eq(param,"us-ascii"))return WEB_ENCODING;
            }
            break;
        }
        param++;
    }
    if(!p->saving) br_init(&p->doc,plain);
    return 0;
}
static int b_frame(Tab *p) {
    int n=p->frame.size;
    const char *s=(const char *)p->chunk;
    if(p->frame.type<=DL_TYPE && (!n || n>DL_MAX_TEXT || s[n-1] || len(s)!=(size_t)n-1))return DL_HTTP;
    switch(p->frame.type) {
    case DL_START: case DL_REDIRECT: case DL_FINAL:
        if(p->phase!=(p->frame.type!=DL_START))return DL_HTTP;
        copystr(p->transfer,s,sizeof p->transfer);
        if(!p->saving && p->frame.type==DL_FINAL){
            // Fragments are not sent in GET. A redirect can override the
            // initial one (including an explicit empty '#').
            const char *suffix=b_hash(p->address);
            char address[DL_MAX_TEXT];
            if(*b_hash(p->transfer)){
                p->restore=-1;p->pending_anchor=1;suffix="";
            }
            if(!join(address,sizeof address,s,suffix))return DL_URL;
            copystr(p->address,address,sizeof p->address);
            p->verified=starts(s,"https://");
            if(p->mode!=ADDRESS)copystr(p->edit,p->address,sizeof p->edit);
            if(p->here&&!eq(p->here->url,p->address)){
                Place *h=b_place(p->address);
                if(h){Place *old=p->here;h->pos=old->pos;h->next=old->next;h->prev=old->prev;
                    if(h->next)h->next->prev=h;
                    if(h->prev)h->prev->next=h;
                    p->here=h;br_free(old);}
            }
        }
        p->phase=p->frame.type==DL_FINAL?2:1;
        if(p->phase==2)p->code=p->frame.value;
        break;
    case DL_TYPE:
        if(p->phase!=2)return DL_HTTP;
        if(!copystr(p->mime,s,sizeof p->mime)) { p->mime[0]=0; p->ignored=WEB_BINARY; }
        else p->ignored=b_mime(p);
        p->phase=3; break;
    case DL_LENGTH:
        if(p->phase!=3||n)return DL_HTTP;
        p->phase=4; p->expected=p->frame.value; break;
    case DL_CHUNK:
        if(p->phase!=4||!n||p->frame.value!=p->bytes+(unsigned)n||p->frame.value>p->expected)return DL_HTTP;
        p->bytes=p->frame.value;
        if((p->saving || p->ignored) && p==tab && (uint64_t)time_ms()>=p->nextpaint){
            dirty=1;p->nextpaint=time_ms()+125;
        }
        return p->saving?download_push(&b_spool,p->chunk,n):b_feed(p,s,n);
    default: return DL_HTTP;
    }
    return 0;
}
static int b_read(Tab *p) {
    unsigned char in[4096];
    int n=read(p->fd,in,sizeof in);
    if(n<0)return DL_SHORT;
    if(!n){close(p->fd);p->fd=-1;}
    for(int i=0;i<n;i++){
        if((unsigned)p->used<sizeof p->frame)((unsigned char *)&p->frame)[p->used]=in[i];
        else p->chunk[p->used-sizeof p->frame]=in[i];
        if((unsigned)++p->used<sizeof p->frame)continue;
        if(p->frame.size>sizeof p->chunk)return DL_HTTP;
        if((unsigned)p->used==sizeof p->frame+p->frame.size){p->used=0;int r=b_frame(p);if(r)return r;}
    }
    return 0;
}
static void b_net(Tab *p,const char *url,int save) {
    char args[DL_MAX_TEXT+18]="/bin/net\0--stream";
    if(!copystr(args+18,url,DL_MAX_TEXT)){b_end(p,DL_URL);return;}
    *b_hash(args+18)=0;copystr(p->transfer,args+18,sizeof p->transfer);
    p->phase=p->code=p->exited=p->child_error=p->used=p->ignored=0;
    p->mime[0]=0;p->saving=save;p->choose=0;p->expected=UINT64_MAX;
    p->nextpaint=p->bytes=0;p->began=time_ms();
    if(save)b_spool.used=0;
    int id=call(SYS_PREPARE,(uintptr_t)args,19+len(args+18),(uintptr_t)args,0,UINT64_MAX);
    if(id<0){b_end(p,id);return;}
    p->pid=id; p->fd=call(SYS_CONNECT,0,id,0,0,0);
    if(p->fd<0||group(id,2)<0)b_end(p,DL_MEMORY);
    else b_status(p,save?"Сохранение... Esc: отмена":"Соединение... Esc: стоп");
}
static void b_layout(Tab *p) {
    if(!W || p->cache_lost)return;
    int bottom=max(1,b_bottom()-b_top());
    if(!p->needs_layout && p->wide==W){
        p->y=clamp(p->y,0,max(0,p->doc.height-bottom));return;
    }
    if(p->wide && p->wide!=W && p->restore<0 && !p->pending_anchor)
        p->restore=br_pos_at_y(&p->doc,p->y);
    if(!br_layout(&p->doc,W-4,p->reader,p->zoom)){
        if(!p->saving && (p->pid || p->local>=0))b_end(p,WEB_MARKUP);
        else b_status(p,p->doc.error?p->doc.error:"Не хватает памяти для раскладки");
        p->needs_layout=0;p->ready_log=0;p->wide=W;
        return;
    }
    p->wide=W;p->needs_layout=0;
    if(p->pending_anchor){
        const char *f=b_hash(p->address);
        int pos=*f?br_anchor(&p->doc,f+1):-1;
        if(pos>=0) {
            p->y=br_y_at_pos(&p->doc,pos); p->pending_anchor=0;
            b_logval("Browser: anchor pos=",pos,"\n");
        } else if(!p->pid && p->local<0){
            p->pending_anchor=0;b_status(p,"Якорь не найден");
        }
    }
    if(p->restore>=0 && (p->restore<=p->doc.len || (!p->pid && p->local<0))){
        p->y=br_y_at_pos(&p->doc,min(p->restore,p->doc.len)); p->restore=-1;
    }
    p->y=clamp(p->y,0,max(0,p->doc.height-bottom));
}
static void b_start(Tab *p,int force,int restore) {
    char base[DL_MAX_TEXT]; copystr(base,p->here->url,sizeof base);
    int same=b_same(p->address,base)&&!p->cache_lost;
    int fragment=*b_hash(base)!=0;
    *b_hash(base)=0;
    p->mode=BROWSE;p->sel=p->end=0;p->focuslink=-1;p->dragging=0;
    if(force || !same) {
        b_stop(p);
        if(p==tab)b_image_drop();
        br_drop(&p->doc); br_init(&p->doc,0);
        p->wide=p->y=p->phase=p->code=p->ignored=p->verified=0;p->mime[0]=p->transfer[0]=0;
        p->bytes=p->nextpaint=p->ready_log=p->first_log=0;p->expected=UINT64_MAX;
        p->began=time_ms();p->cache_lost=0;
    }
    p->restore=restore;p->pending_anchor=fragment && restore<0;
    copystr(p->address,p->here->url,sizeof p->address);
    copystr(p->edit,p->address,sizeof p->edit); p->needs_layout=1;
    if(!force && same){
        p->y=0; b_layout(p);dirty=1;return;
    }
    b_status(p,"");
    if(starts(base,"help:")) {
        const char *html=help12(base);
        if(!html){b_status(p,"Нет такой страницы справки");return;}
        p->bytes=len(html);
        int r=b_feed(p,html,p->bytes);
        b_end(p,r);
    } else if(b_remote(base)) b_net(p,p->address,0);
    else if(b_local[0] && eq(base,b_local)){
        p->local=open(b_local_path,O_READ);
        if(p->local<0){b_status(p,"Нет права на выбранный файл");return;}
        b_status(p,"Открытие файла...");
    } else b_status(p,"Откройте локальный файл через Ctrl+O");
}
static int b_go(Tab *p,const char *url) {
    Place *h=b_place(url);
    if(!h){b_status(p,"Недостаточно памяти для истории");return 0;}
    b_keep(p);
    if(p->here){b_forget(p->here->next,1);p->here->next=h;h->prev=p->here;}
    p->here=h;b_start(p,0,-1);return 1;
}
static void b_hist(Tab *p,int fwd) {
    if(!p->here)return;
    Place *h=fwd?p->here->next:p->here->prev;
    if(!h){b_status(p,"В истории нет страницы");return;}
    b_keep(p);p->here=h;b_start(p,0,h->pos);
    b_logval("Browser: history pos=",max(0,h->pos),"\n");
}
static int b_resolve(Tab *p,const char *ref,char *out,int n,int typed) {
    if(!ref || !*ref)return 0;
    if(typed && b_local[0] && b_same(ref,b_local))return copystr(out,ref,n);
    if(!typed && ref[0]=='#' && starts(p->address,"local:")){
        char buf[DL_MAX_TEXT];copystr(buf,p->address,sizeof buf);*b_hash(buf)=0;
        return join(out,n,buf,ref);
    }
    if(!typed && starts(p->address,"local:") && !b_remote(ref))return 0;
    if(!typed && b_remote(p->address) && starts(ref,"help:"))return 0;
    if(url12(out,n,typed?"":p->address,ref)) return 1;
    if(typed && !contains(ref,':') && !contains(ref,' ') && ref[0]!='/' && contains(ref,'.')) {
        char buf[DL_MAX_TEXT];return join(buf,sizeof buf,"https://",ref)&&url12(out,n,"",buf);
    }
    return 0;
}
static void b_follow(Tab *p,const char *s,int typed) {
    char dest[DL_MAX_TEXT];
    if(!b_resolve(p,s,dest,sizeof dest,typed)){b_status(p,"Недопустимый адрес или переход");return;}
    if(typed && p->here && eq(dest,p->address) && !*b_hash(dest)){
        b_keep(p);b_start(p,1,p->here->pos);return;
    }
    b_go(p,dest);
}
static void b_switch(Tab *p) {
    if(!p)return;
    if(tab){b_keep(tab);tab->dragging=0;b_image_drop();}
    tab=p;dirty=1;message[0]=0;
}
static void b_new(const char *url) {
    Tab *p=br_alloc(sizeof *p);
    if(!p){if(tab)b_status(tab,"Недостаточно памяти для вкладки");return;}
    *p=(Tab){.fd=-1,.local=-1,.focuslink=-1,.zoom=1,.image=-1,.restore=-1,.next=b_head};
    br_init(&p->doc,0);
    if(b_head)b_head->prev=p;
    b_head=p;b_count++;b_switch(p);b_go(p,url);
}
static void b_close(void) {
    Tab *p=tab;
    if(!p)return;
    Tab *other=p->next?p->next:p->prev;
    b_stop(p);b_image_drop();
    if(p->prev)p->prev->next=p->next;else b_head=p->next;
    if(p->next)p->next->prev=p->prev;
    if(p->here){b_forget(p->here->next,1);b_forget(p->here,0);}
    br_drop(&p->doc);br_free(p);tab=other;b_count--;dirty=1;
    if(!tab)done=1;
}
static void web_cancel(void) {
    while(tab)b_close();
    br_free(b_marks);b_marks=0;
}
static void web_init(const char *arg) {
    if(arg && *arg=='/' && copystr(b_local_path,arg,sizeof b_local_path)) {
        // '#' and '%' may be part of the granted filename. Escape only for
        // display/history; we always open the original, exact object name.
        int n=6;
        copystr(b_local,"local:",sizeof b_local);
        for(;*arg;arg++) {
            if(*arg=='#'||*arg=='%') {
                b_local[n++]='%';b_local[n++]='2';b_local[n++]=*arg=='#'?'3':'5';
            } else b_local[n++]=*arg;
        }
        b_local[n]=0;
        b_new(b_local);
    } else b_new(b_home);
}
// One bounded bookmark document; URLs are data, never passed to shell or open().
static int b_loadmarks(Tab *p) {
    if(!b_marks)b_marks=br_alloc(8193);
    if(!b_marks){b_status(p,"Нет памяти для закладок");return 0;}
    int n=bookmark12_read(b_marks,8192);
    if(n<0||n>8192){
        b_marks[0]=0;
        b_status(p,n==-EINVAL?"Файл закладок повреждён":
                   n==-EBUSY?"Закладки заняты. Закройте редактор":
                   n==-E2BIG?"Файл закладок больше 8 КиБ":"Не удалось прочитать закладки");
        return 0;
    }
    b_marks[n]=0;
    for(int i=0;i<n;i++)if((unsigned char)b_marks[i]<32 && b_marks[i]!='\n'){
        b_marks[0]=0;b_status(p,"Файл закладок повреждён");return 0;
    }
    return 1;
}
static int b_markline(int num,int *at,int *size){
    if(!b_marks || num<0)return 0;
    int i=0,k=0;while(b_marks[i]){
        int start=i;while(b_marks[i]&&b_marks[i]!='\n')i++;
        if(i>start && k++==num){*at=start;*size=i-start;return 1;}
        if(b_marks[i])i++;
    } return 0;
}
static void b_book(Tab *p,const char *wanted,int remove_only){
    if(!b_loadmarks(p))return;
    int i=0,n=0,k=0,total=len(b_marks),rm=0;
    while(b_markline(k++,&i,&n)){
        if((size_t)n!=len(wanted))continue;
        int j=0;while(j<n && b_marks[i+j]==wanted[j])j++;
        if(j!=n)continue;
        int end=i+n+(b_marks[i+n]=='\n');
        for(j=end;j<=total;j++)b_marks[i+j-end]=b_marks[j];
        rm=1;break;
    }
    if(!rm) {
        if(remove_only){b_status(p,"Запись уже удалена");return;}
        if(!b_remote(wanted)&&!starts(wanted,"help:")){b_status(p,"Локальный файл открывается через диалог");return;}
        if((size_t)total+len(wanted)+2>8192){b_status(p,"Файл закладок заполнен");return;}
        if(total && b_marks[total-1]!='\n')b_marks[total++]='\n';
        copystr(b_marks+total,wanted,8193-total);total+=len(wanted);
        b_marks[total++]='\n';b_marks[total]=0;
    }
    if(bookmark12_write(b_marks,len(b_marks))<0) {
        b_loadmarks(p);
        b_status(p,"Не удалось записать закладки");
    }
    else {b_status(p,rm?"Закладка удалена":"Закладка добавлена");print(rm?"Browser: bookmark removed\n":"Browser: bookmark added\n");}
}
static void b_pick_save(Tab *p) {
    const char *s=p->mode==ADDRESS?p->edit:p->address;
    if(b_save){b_status(p,"Завершите предыдущую загрузку");return;}
    char u[DL_MAX_TEXT];
    if(!b_resolve(p,s,u,sizeof u,1)||!b_remote(u)){b_status(p,"Сохранение: нужен адрес HTTP(S)");return;}
    b_stop(p);p->mode=BROWSE;copystr(p->transfer,u,sizeof p->transfer);
    int r=browser_pick_save();
    if(r<0){b_status(p,"Диалог недоступен");return;}
    b_save=p;p->choose=1;b_status(p,"Выберите файл");
}
static void b_scroll(Tab *p,int delta) {
    p->restore=-1;p->pending_anchor=0;
    p->y=clamp(p->y+delta,0,max(0,p->doc.height-max(1,b_bottom()-b_top())));
    p->scroll_at=time_ms();p->scroll_log=1;
}
static void b_showpos(Tab *p,int pos) {
    p->restore=-1;p->pending_anchor=0;
    br_reveal(&p->doc,pos);
    int y=br_y_at_pos(&p->doc,pos), h=b_bottom()-b_top();
    if(y<p->y || y+20>p->y+h)p->y=clamp(y-8,0,max(0,p->doc.height-max(1,h)));
}
static void b_find(Tab *p,int rev,int repeat){
    if(!*p->query)return;
    int start=repeat?(rev?min(p->sel,p->end)-1:max(p->sel,p->end)):(rev?-1:0);
    int at=br_find(&p->doc,p->query,start,rev);
    if(at<0){b_status(p,"Совпадений нет");return;}
    p->sel=at;p->end=min(p->doc.len,at+(int)len(p->query));p->focuslink=-1;
    b_showpos(p,at);b_status(p,"Совпадение: F3 / Shift+F3");
    b_logval("Browser: find pos=",at,"\n");
}
static void b_copy(Tab *p) {
    int a=min(p->sel,p->end),n=max(p->sel,p->end)-a;
    const char *text=0;
    if(p->mode==ADDRESS){
        if(p->reselect && *p->edit){text=p->edit;n=len(text);}
    }else if(n>0 && a>=0 && a+n<=p->doc.len)text=p->doc.text+a;
    if(!text){b_status(p,"Нет выделения");return;}
    int r=gui(23,0,text,n,0);
    if(r>=0){b_status(p,"Выделение скопировано");b_logval("Browser: copied bytes=",n,"\n");}
    else b_status(p,"Буфер не принял выделение");
}
static void b_debug(Tab *p){
    char safe[DL_MAX_TEXT];int i=0;
    for(;p->address[i]&&i<DL_MAX_TEXT-1;i++){
        unsigned char c=p->address[i];safe[i]=c>=32&&c<=126?c:'?';
    }
    safe[i]=0;print("Browser: state ");print(safe);print(" pos=");
    number(br_pos_at_y(&p->doc,p->y));b_logval(" tabs=",b_count,"\n");
}
static void b_editkey(Tab *p,Event e,char *dst,int cap) {
    if(p->reselect && (e.b>=32 || e.b==22 || e.b==8))dst[0]=0;
    p->reselect=0;textkey(e,dst,cap);
}
static void b_markaction(Tab *p,int openit) {
    int a,n;char u[DL_MAX_TEXT];
    if(!b_markline(p->bookline,&a,&n)||n<1||n>=DL_MAX_TEXT)return;
    for(int i=0;i<n;i++)u[i]=b_marks[a+i];
    u[n]=0;
    if(openit)b_follow(p,u,1);
    else {
        b_book(p,u,1);
        if(p->bookline && !b_markline(p->bookline,&a,&n))p->bookline--;
    }
}
static void web_event(Event e) {
    Tab *p=tab;
    if(e.t==DOWNLOAD_PICKED){
        if(!b_save || !b_save->choose || !browser_pick_current(e))return;
        if(gui(62,0,0,0,0)==1)b_net(b_save,b_save->transfer,1);
        else b_end(b_save,1);
        return;
    }
    if(!p){
        if(e.t==KEY && e.b==20)b_new(b_home);
        return;
    }
    int top=b_top(),bot=b_bottom();
    if(e.t==KEY) {
        int ctrl=(e.c&CTRL)!=0, sh=(e.c&SHIFT)!=0;
        if(ctrl){
            if(e.a==20){b_new(b_home);return;} // T
            if(e.a==17){b_close();return;} // W
            if(e.a==15){ // cycle, including past tail
                Tab *q=sh?p->prev:p->next;
                if(!q){q=b_head;if(sh)while(q->next)q=q->next;}
                b_switch(q);return;
            }
            if(e.a==38 || e.a==22){p->mode=ADDRESS;p->reselect=1; // L/U
                copystr(p->edit,e.a==22?"":p->address,sizeof p->edit);return;}
            if(e.a==33){p->mode=FIND;p->reselect=1;return;}
            if(e.a==19){if(p->here){b_keep(p);b_start(p,1,p->here->pos);}return;}
            if(e.a==31){b_pick_save(p);return;}
            if(e.a==46){b_copy(p);return;}
            if(e.a==32){b_book(p,p->address,0);return;}
            if(e.a==48){
                if(p->mode==BOOKS){p->mode=BROWSE;return;}
                if(b_loadmarks(p)){p->mode=BOOKS;p->bookline=0;
                    int at,n,i=0;while(b_markline(i,&at,&n))i++;
                    b_logval("Browser: bookmarks=",i,"\n");}
                return;
            }
            if(e.a==35){if(p->here){b_forget(p->here->prev,0);b_forget(p->here->next,1);
                p->here->prev=p->here->next=0;}b_status(p,"История вкладки очищена");return;}
        }
        if(e.a==1){
            b_cancel(p);
            p->mode=BROWSE;p->reselect=0;return;
        }
        if(e.a==61 || (ctrl && e.a==34)){b_find(p,sh,1);return;}
        if(e.a==64){ // F6: author, native, native 2x
            if(p->restore<0 && !p->pending_anchor)p->restore=br_pos_at_y(&p->doc,p->y);
            if(!p->reader){p->reader=1;p->zoom=1;}
            else if(p->zoom==1)p->zoom=2;
            else {p->reader=0;p->zoom=1;}
            p->needs_layout=1;
            b_status(p,!p->reader?"Оформление страницы":p->zoom==1?"Только чтение":"Только чтение: 200%");return;
        }
        if(e.a==65){b_image_drop();p->image_on=!p->image_on;
            b_status(p,p->image_on?"Изображения включены":"Изображения выключены");return;}
        if(e.a==66){b_diag=!b_diag;b_debug(p);return;}
        if(p->mode==BOOKS){
            int a,n;
            if(e.a==72 && p->bookline)p->bookline--;
            if(e.a==80 && b_markline(p->bookline+1,&a,&n))p->bookline++;
            if(e.a==28||e.a==83)b_markaction(p,e.a==28);
            return;
        }
        if(p->mode==ADDRESS){
            if(e.a==28){b_follow(p,p->edit,1);return;}
            b_editkey(p,e,p->edit,sizeof p->edit);return;
        }
        if(p->mode==FIND){
            if(e.a==28){b_find(p,sh,0);p->mode=BROWSE;return;}
            b_editkey(p,e,p->query,sizeof p->query);return;
        }
        if(e.a==14){b_hist(p,sh);return;}
        if(e.a==15 && p->doc.nlinks) {
            int n=p->doc.nlinks;
            p->focuslink=p->focuslink<0?(sh?n-1:0):(p->focuslink+n+(sh?-1:1))%n;
            int pos=br_link_pos(&p->doc,p->focuslink);
            p->sel=p->end=pos;b_showpos(p,pos);
            b_status(p,br_href(&p->doc,p->focuslink));return;
        }
        if(e.a==28) {
            if(p->focuslink>=0)b_follow(p,br_href(&p->doc,p->focuslink),0);
            else if(p->here){b_keep(p);b_start(p,1,p->here->pos);}
            return;
        }
        if(sh && (e.a==75||e.a==77)){
            int v=clamp(p->end,0,p->doc.len);
            if(e.a==75&&v){do{v--;}while(v && (p->doc.text[v]&192)==128);}
            if(e.a==77&&v<p->doc.len){do{v++;}while(v<p->doc.len && (p->doc.text[v]&192)==128);}
            p->end=v;b_showpos(p,v);return;
        }
        if(e.a==75||e.a==77){br_pan(&p->doc,p->y+min(44,max(1,(bot-top)/2)),e.a==75?-48:48);return;}
        int delta=e.a==72?-20:e.a==80?20:e.a==73?top-bot+20:e.a==81||e.a==57?bot-top-20:
            e.a==71?-p->y:e.a==79?p->doc.height-p->y:0;
        if(delta)b_scroll(p,delta);
        return;
    }
    if(e.t==BUTTON && e.d && e.b>=top){
        if(e.f&SHIFT)br_pan(&p->doc,p->y+e.b-top,e.d>0?64:-64);
        else b_scroll(p,e.d>0?60:-60);
        return;
    }
    int idx=e.t==BUTTON && e.b>=top && e.b<bot?br_link_at(&p->doc,e.a,p->y+e.b-top):-1;
    if(click(e)){
        if(e.b>=0 && e.b<28){
            if(e.a>=W-31)b_new(b_home);
            else if(e.a>=W-60)b_close();
            else { // compact strip: current, then its neighbours
                int w=b_slot(),slot=e.a/w;
                if(slot<0 || slot>=b_count || (slot+1)*w>W-62)return;
                Tab *q=p; while(slot-- && q)q=q->next?q->next:b_head;
                b_switch(q);
            }
            return;
        }
        if(e.b>=28 && e.b<top){
            if(e.b>=TOP12)return;
            if(e.a<26)b_hist(p,0);
            else if(e.a<52)b_hist(p,1);
            else if(e.a<79){if(b_busy(p))b_cancel(p);
                else if(p->here){b_keep(p);b_start(p,1,p->here->pos);}}
            else if(e.a>=W-30)b_book(p,p->address,0);
            else {p->mode=ADDRESS;p->reselect=1;copystr(p->edit,p->address,sizeof p->edit);}
            return;
        }
        if(p->mode==BOOKS && e.b>=top && e.b<bot){
            int rows=max(1,(bot-top-27)/23);
            if(e.b>=top+27){p->bookline=max(0,p->bookline-rows+1)+(e.b-top-27)/23;b_markaction(p,1);}
            return;
        }
        if(e.b>=top && e.b<bot){
            p->mode=BROWSE;p->dragging=1;p->clicklink=idx;p->focuslink=-1;
            p->end=br_hit(&p->doc,e.a,p->y+e.b-top);if(!(e.f&SHIFT))p->sel=p->end;
        }
    } else if(p->dragging && ((e.t==MOVE&&(e.c&1)) || (e.t==BUTTON&&!(e.c&1)))){
        p->end=br_hit(&p->doc,e.a,p->y+clamp(e.b,top,max(top,bot-1))-top);
        if(e.t==BUTTON){
            p->dragging=0;
            if(e.b>=top && e.b<bot && idx>=0 && idx==p->clicklink && p->sel==p->end)b_follow(p,br_href(&p->doc,idx),0);
        }
    }
}
static void b_autopicture(Tab *p) {
    if(!p->image_on || p->mode==BOOKS || p->cache_lost || p->doc.error || !p->doc.nimages)return;
    int x,y,w,h,near=-1;
    for(int i=0;i<p->doc.nimages;i++) {
        if(br_image_box(&p->doc,i,&x,&y,&w,&h) && y+h>p->y && y<p->y+max(1,b_bottom()-b_top())+32){near=i;break;}
    }
    if(near==p->image)return;
    b_image_drop();
    if(near<0)return;
    p->image=near;
    char resolved[DL_MAX_TEXT];
    if(!b_resolve(p,br_src(&p->doc,near),resolved,sizeof resolved,0))return;
    if(!b_remote(resolved) && !(starts(p->address,"help:")&&eq(resolved,"help:sample.png")))return;
    int r=raster12_get(resolved,starts(p->address,"https://"));
    if(r<0)print("Browser: image unavailable\n");
}
static void web_draw(void) {
    Tab *p=tab;
    fill(0,0,W,H,t.bg);
    if(!p){label(4,4,"Нет памяти. Ctrl+T: повторить",W,t.warn);return;}
    b_layout(p);
    int top=b_top(),bot=b_bottom();
    if(p->mode!=BOOKS && bot>top){
        b_autopicture(p);
        if(p->needs_layout)b_layout(p); // previous bitmap dropped outside viewport
        br_draw(&p->doc,top,bot,p->y,min(p->sel,p->end),max(p->sel,p->end),p->focuslink);
        if(b_image_ready && p->image>=0){
            int x,y,w,h;
            if(br_image_box(&p->doc,p->image,&x,&y,&w,&h))
                raster12_blit(x,y-p->y+top,top,bot,w,h);
        }
        scroll(p->y,bot-top,p->doc.height,top,bot-top);
    } else if(bot>top){
        label(8,top+4,"Закладки    Enter: открыть   Del: удалить",W-4,t.accent);
        int rows=max(1,(bot-top-27)/23),start=max(0,p->bookline-rows+1),at,n;
        for(int i=start,y=top+27;y+18<=bot && b_markline(i,&at,&n);i++,y+=23){
            if(i==p->bookline)fill(4,y-2,W-8,22,t.sel);
            char end=b_marks[at+n];b_marks[at+n]=0;label(8,y,b_marks+at,W-4,t.text);b_marks[at+n]=end;
        }
    }
    // Draw the trusted chrome LAST; no document coordinates can cover it.
    fill(0,0,W,top,t.panel);
    int w=b_slot(),j=0;Tab *q=p;
    do{
        int x=w*j;
        fill(x,0,w-2,26,j?t.bar:t.sel);
        label(x+7,5,q->doc.title[0]?q->doc.title:q->address,min(W-62,x+w-5),j?t.dim:t.text);
        q=q->next?q->next:b_head;j++;
    }while(q!=p&&(j+1)*w<=W-62);
    button(W-58,1,25,"x",0);button(W-30,1,27,"+",0);
    button(2,31,23,"<",0);button(28,31,23,">",0);button(54,31,23,b_busy(p)?"x":"R",0);
    int r=max(82,W-33);
    if(p->mode==ADDRESS && (!p->reselect || !*p->edit))field(80,30,max(4,r-80),p->edit);
    else{
        const char *address=p->mode==ADDRESS?p->edit:p->address;
        fill(80,30,r-80,26,p->mode==ADDRESS?t.sel:t.term);
        if(p->mode==ADDRESS)border(80,30,r-80,26,t.accent);
        if(width(address)>r-87){
            int x=label(84,36,address,r-27,t.text);label(x,36,"...",r-3,t.dim);
        }else label(84,36,address,r-3,t.text);
    }
    button(W-29,31,26,"*",0);fill(0,63,W,1,t.line);
    if(p->mode==FIND){label(5,TOP12+6,"Поиск",52,t.dim);field(57,TOP12,W-61,p->query);}
    if(b_detail()){
        int dy=top-24,a=5;
        fill(0,dy,W,23,t.bar);
        if(!p->pid){
            if(p->code)a=num(a,dy+3,p->code,t.accent)+6;
            a=num(a,dy+3,p->bytes,t.text);
            a=label(a,dy+3," Б",W,t.dim)+6;
            if(*p->mime)a=label(a,dy+3,p->mime,W,t.dim)+6;
        }
        label(a,dy+3,*p->transfer?p->transfer:p->address,W-4,t.text);
    }
    fill(0,bot,W,23,t.bar);
    int x=5;const char *trust=p->saving?"Запись":p->mode==ADDRESS?"Адрес":
        starts(p->address,"https://")?(p->verified?"HTTPS / TLS":p->pid?"HTTPS...":"HTTPS ?"):
        starts(p->address,"http://")?"HTTP":starts(p->address,"local:")?"Файл":"Справка";
    x=label(x,bot+3,trust,W,t.accent)+10;
    if(*message)label(x,bot+3,message,W-2,t.warn);
    else if(p->pid){
        if(p->code){x=num(x,bot+3,p->code,t.text)+6;}
        x=num(x,bot+3,p->bytes,t.text);x=label(x,bot+3," Б",W,t.dim)+6;
        if(p->expected!=UINT64_MAX){
            x=num(x,bot+3,p->expected?(p->bytes>UINT64_MAX/100?p->bytes/(1+p->expected/100):p->bytes*100/p->expected):100,t.accent);
            x=label(x,bot+3,"%",W,t.dim)+6;
        }
        uint64_t dt=time_ms()-p->began;
        x=num(x,bot+3,dt?p->bytes*1000/dt:0,t.text);x=label(x,bot+3," Б/с",W,t.dim)+6;
        label(x,bot+3,"Esc: стоп",W,t.dim);
    } else {
        const char *keys="Ctrl+L адрес   Ctrl+F поиск   Ctrl+B закладки";
        if(width(keys)>W-x-2)keys="Ctrl+L адрес   Ctrl+F поиск";
        if(width(keys)>W-x-2)keys="Ctrl+L адрес";
        label(x,bot+3,*p->notice?p->notice:keys,W-2,t.dim);
    }
}
static void web_painted(void){
    br_free(br_previous_canvas);br_previous_canvas=0;
    if(!tab)return;
    if(!tab->first_log && tab->doc.nlines && tab->mode!=BOOKS && b_bottom()>b_top()){
        tab->first_log=1;b_logval("Browser: first ms=",time_ms()-tab->began,"\n");
    }
    if(tab->ready_log){tab->ready_log=0;b_logval("Browser: ready ms=",time_ms()-tab->began,"\n");}
    if(tab->scroll_log){tab->scroll_log=0;b_logval("Browser: scroll ms=",time_ms()-tab->scroll_at,"\n");}
}
// Wait without polling while idle. WAIT_MAX bounds one registration vector,
// NOT the number of tabs or requests. If saturated, sweep all on a 20 ms tick.
static int web_wait(Event *e) {
    WaitSource s[WAIT_MAX]={{0,WAIT_GUI}};
    int n=1;uint64_t until=UINT64_MAX;
    for(Tab *p=b_head;p;p=p->next) {
        if(p->local>=0)until=0;
        if(!p->pid)continue;
        if(p->fd>=0 && n<WAIT_MAX)s[n++]=(WaitSource){p->fd,WAIT_READ};
        if(!p->exited && n<WAIT_MAX)s[n++]=(WaitSource){p->pid,WAIT_CHILD};
        if(n==WAIT_MAX && until==UINT64_MAX)until=time_ms()+20;
    }
    if(ra12.busy && until!=0)until=time_ms()+10;
    // A throttled tail must still reach the screen when the sender pauses.
    if(tab && W && tab->pid && tab->needs_layout && tab->nextpaint<until)
        until=tab->nextpaint;
    long mask=wait_any(s,n,until);
    if(mask<0)return -1;
    return mask&1 ? gui(21,0,e,0,0):0;
}
static void web_service(void) {
    for(Tab *p=b_head;p;p=p->next){
        b_worker=p;
        if(p->local>=0){
            int n=read(p->local,p->chunk,sizeof p->chunk);
            if(n<=0)b_end(p,n<0?DL_SHORT:0);
            else {p->bytes+=n;int r=b_feed(p,p->chunk,n);if(r)b_end(p,r);}
        }
        if(!p->pid)continue;
        for(int i=0;i<4 && p->fd>=0;i++) {
            WaitSource s={p->fd,WAIT_READ};
            long ready=wait_any(&s,1,0);
            if(ready<0){b_end(p,DL_SHORT);break;}
            if(!ready)break;
            int r=b_read(p);if(r){b_end(p,r);break;}
        }
        if(!p->pid)continue;
        if(!p->exited) {
            WaitSource s={p->pid,WAIT_CHILD};
            if(wait_any(&s,1,0)>0) {
                int r=observe(p->pid,0);p->exited=1;
                p->child_error=!r || (r>=DL_NETWORK && r<=DL_FUTURE)?r:DL_SHORT;
            }
        }
        if(p->fd<0 && p->exited)b_end(p,p->child_error?p->child_error:
             p->used || p->phase!=4 || (p->expected!=UINT64_MAX && p->bytes!=p->expected)?DL_SHORT:0);
    }
    b_worker=0;
    if(tab && tab->needs_layout && (uint64_t)time_ms()>=tab->nextpaint)dirty=1;
    int r=raster12_tick();
    if(r>0 && tab && tab->image>=0) {
        if(tab->y && tab->restore<0 && !tab->pending_anchor)
            tab->restore=br_pos_at_y(&tab->doc,tab->y);
        br_image_size(&tab->doc,tab->image,ra12.w,ra12.h);
        b_image_ready=1;tab->needs_layout=1;dirty=1;print("Browser: image ready\n");
    } else if(r<0) {dirty=1; print("Browser: image unavailable\n");}
}
