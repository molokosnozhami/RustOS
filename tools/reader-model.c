// Hosted harness for the exact parser, layout/hit and framebuffer paint paths.
#include "../sdk/desktop/gui.h"
extern void *malloc(size_t);
extern void free(void *);
extern int puts(const char *);
extern void abort(void);
static int requests,fail_at,outstanding;
static void *br_alloc(size_t n){
    void *p=++requests==fail_at?0:malloc(n);
    if(p)outstanding++;
    return p;
}
static void br_free(void *p){if(p)outstanding--;free(p);}
#include "../sdk/desktop/reader.h"
#define CHECK(e) do{if(!(e)){puts(#e);abort();}}while(0)
static const char article[]=
    "<!DOCTYPE html><head><meta charset=UTF-8><title>Статья &amp; тест</title>"
    "<style>/* A */ @media print {p {color:red}} p {color:red} .k{color:#246}"
    "#one{color:teal} .gone {display:none}</style><script> if (a<b) z='>';</SCRIPT></head>"
    "<body><h1>Память</h1><p class=k id=one>Ёж &amp; буферы <a href='more?q=a&amp;b=c'>здесь</a>"
    "<!--not > text--><span class=gone>secret</span><p style='color:#f00'>Следующий"
    "<pre id='cmd'>cat  /notes\n   echo  &#x421;</pre><ol><li>один<li>два</ol>"
    "<table><tr><th>Имя<th>Ключ<tr><td>A<td>Б</table>"
    "<img src='ok.png' alt='Схема'><p>Закончено.";
static void exercise(int chunk){
    BrDoc d;br_init(&d,0);int n=len(article);
    for(int i=0;i<n;i+=chunk){
        CHECK(br_feed(&d,article+i,min(chunk,n-i),i+chunk>=n));CHECK(br_layout(&d,152,0,1));
    }
    CHECK(br_eq(d.title,"Статья & тест")&&d.script);
    CHECK(br_eq(d.text,"Память\nЁж & буферы здесь\nСледующий\ncat  /notes\n   echo  С\n1. один\n2. два\nИмя\tКлюч\nA\tБ\nСхема\nЗакончено."));
    CHECK(br_eq(br_href(&d,0),"more?q=a&b=c")&&d.nlinks==1);
    CHECK(br_find(&d,"ёЖ",0,0)==br_anchor(&d,"one"));
    CHECK(d.runs[br_run(&d,br_anchor(&d,"one"))].s.fg==0x008080);
    CHECK(d.runs[br_run(&d,br_find(&d,"Следующий",0,1))].s.fg==0xff0000);
    int command=br_anchor(&d,"cmd"),cy=br_y_at_pos(&d,command);
    CHECK(command==br_find(&d,"cat  /notes",0,1)&&br_pos_at_y(&d,cy)==command);
    int link=br_find(&d,"здесь",0,0);
    BrLine line=d.lines[br_line_pos(&d,link)];int ok=0;
    for(int x=line.x;x<152;x++)if(br_link_at(&d,x,line.y+5)==0)ok=1;
    CHECK(ok);
    int x,y,w,h;CHECK(br_image_box(&d,0,&x,&y,&w,&h));
    br_image_size(&d,0,320,160);CHECK(br_layout(&d,152,0,1)&&br_image_box(&d,0,&x,&y,&w,&h));
    CHECK(w>100&&h==w/2);
    CHECK(br_layout(&d,48,1,2)&&br_pan(&d,br_y_at_pos(&d,command),120));
    int hit=br_hit(&d,15,br_y_at_pos(&d,command)+1);CHECK(hit>command);
    W=48;H=64;static U pic[48*64];canvas=pic;theme(0);
    for(int i=0;i<48*64;i++)pic[i]=0x12345678;
    for(int s=0;s<d.height;s+=19)br_draw(&d,8,56,s,2,90,0);
    for(int i=0;i<48*64;i++)if(i<48*8||i>=48*56)CHECK(pic[i]==0x12345678);
    br_drop(&d);
}
static void edges(void){
    BrDoc d;br_init(&d,0);
    const char *weird="\xef\xbb\xbf" "a&#x1f642;<script>\"> <notquoted </script ><b>b</b> &unknown; 2 < 3";
    for(int i=0;weird[i];i++)CHECK(br_feed(&d,weird+i,1,!weird[i+1]));
    CHECK(br_eq(d.text,"a🙂b &unknown; 2 < 3"));br_drop(&d);
    const char *bad="<meta charset=windows-1251><p>abc";
    CHECK(!br_feed(&d,bad,len(bad),1)&&d.error);br_drop(&d);
    br_init(&d,1);const char p[]="x<pre> \r\n\xf0\x80\x80\xaf👩";
    CHECK(br_feed(&d,p,sizeof p-1,1)&&br_eq(d.text,"x<pre> \n�👩"));br_drop(&d);
    // Compare streamed layout to one-shot, including blank trailing pre lines.
    const char *seq[]={"x","\n","\n","xy"," x"," abc"," xyz\n","new paragraph.",0};
    br_init(&d,1);for(int i=0;seq[i];i++){
        CHECK(br_feed(&d,seq[i],len(seq[i]),0)&&br_layout(&d,64,0,1));
        int lines=d.nlines,hh=d.height;d.laid=-1;
        CHECK(br_layout(&d,64,0,1)&&lines==d.nlines&&hh==d.height);
    }br_drop(&d);
}
static void incomplete(void){
    BrDoc d;br_init(&d,0);
    const char *html="<head><title>ok</title><h1>title<p>text <code>  a  b</code>"
        "<table><tr><td>A<td>B<tr><td><td>tail</table>"
        "<p>end<script src='local'>never <p>render";
    CHECK(br_feed(&d,html,len(html),1)&&br_layout(&d,220,0,1));
    CHECK(br_eq(d.text,"title\ntext   a  b\nA\tB\n\ttail\nend")&&d.script);
    CHECK(!(d.runs[br_run(&d,6)].s.flags&BR_HEAD));
    br_drop(&d);
    const char *starts="<style>p{color:navy}.x{color:#abc}#k{color:red}"
        "p{color:blue}p{display:none}#k{display:block}</style>"
        "<p>skipped</p><p id='k' class='x y' style='color:green'><em>shown";
    CHECK(br_feed(&d,starts,len(starts),1)&&br_eq(d.text,"shown"));
    CHECK(d.runs[0].s.fg==0x008000&&(d.runs[0].s.flags&BR_EM));
    br_drop(&d);
    const char *hidden="<p>A<template><p>hidden</p></template>B"
        "<span style='display:none'><p>hidden</p></span>C"
        "<img style='display:inline' alt='   '>D";
    CHECK(br_feed(&d,hidden,len(hidden),1)&&br_eq(d.text,"ABC\n[Изображение]\nD"));
    br_drop(&d);
    for(int i=0;i<96;i++)CHECK(br_feed(&d,"<div>",5,0));
    CHECK(!br_feed(&d,"<div>",5,1)&&d.error);
    br_drop(&d);
}
static void searching(void){
    BrDoc d;br_init(&d,1);
    const char *s="АбаБАБаба Ёж ёж ЁЖ";
    CHECK(br_feed(&d,s,len(s),1));
    // Overlapping matches, starts inside UTF-8 scalars, and wrap both ways.
    CHECK(br_find(&d,"аБа",0,0)==0&&br_find(&d,"АБА",1,0)==4);
    CHECK(br_find(&d,"АБА",13,0)==0&&br_find(&d,"АБА",11,1)==8);
    CHECK(br_find(&d,"аБа",-1,1)==12&&br_find(&d,"ёж",0,1)==29);
    CHECK(br_find(&d,"ЁЖ",21,0)==24&&br_find(&d,"ЁЖ",23,1)==19);
    CHECK(br_find(&d,"я",0,0)==-1&&br_find(&d,"",0,1)==-1);
    br_drop(&d);
    // A long prefix repeated at nearly every position must not cause
    // quadratic search. The final match lies far below the initial viewport.
    char q[128];for(int i=0;i<127;i++)q[i]='a';q[127]=0;
    for(int i=0;i<4096;i++)CHECK(br_feed(&d,q,127,0));
    q[126]='b';CHECK(br_feed(&d,"B",1,1));
    CHECK(br_find(&d,q,0,0)==d.len-127&&br_find(&d,q,1,1)==d.len-127);
    CHECK(br_layout(&d,180,0,1)&&br_y_at_pos(&d,d.len-127)>100000);
    br_drop(&d);
}
static void wide(void){
    BrDoc d;br_init(&d,0);
    const char *pre="<pre style='width:80px'>";
    CHECK(br_feed(&d,pre,len(pre),0));
    const char *chunk="aбвг\tДЕЖЗИ";
    for(int i=0;i<730;i++){
        CHECK(br_feed(&d,chunk,len(chunk),0)&&br_layout(&d,144,0,1));
    }
    const char *end="<a href='#k'>proof</a>\nend</pre><p id=k>unmoved";
    CHECK(br_feed(&d,end,len(end),1)&&br_layout(&d,144,0,1));
    CHECK(d.nlines==3&&d.lines[0].nmark>20);
    BrLine line=d.lines[0];int count=d.nmarks;
    d.laid=-1;
    CHECK(br_layout(&d,144,0,1)&&d.nmarks==count&&line.px==d.lines[0].px);
    int pos=br_find(&d,"proof",0,0);
    CHECK(pos>9000&&br_link_at(&d,line.x+21,line.y)==-1);
    br_reveal(&d,pos);
    int start=line.x+line.px-5*8-br_offset(&d,&line);
    CHECK(br_hit(&d,start,line.y)==pos&&br_link_at(&d,start,line.y)==0);
    CHECK(br_link_at(&d,line.x+80,line.y)==-1);
    br_reveal(&d,0);CHECK(br_hit(&d,line.x,line.y)==0);
    CHECK(!br_pan(&d,br_y_at_pos(&d,br_anchor(&d,"k")),30));
    br_drop(&d);
    const char *table="<table><tr><td>1<td>2<td>3<tr><td>widecolumn<td><td><a href='t'>go</a></table>";
    for(int i=0;table[i];i++){
        CHECK(br_feed(&d,table+i,1,!table[i+1])&&br_layout(&d,62,0,1));
    }
    br_reveal(&d,br_find(&d,"go",0,0));int linked=0;
    for(int x=0;x<62;x++)if(br_link_at(&d,x,d.lines[1].y)==0)linked=1;
    CHECK(linked&&br_layout(&d,400,0,1)&&br_offset(&d,d.lines)==0);
    br_drop(&d);
}
static void ref_budget(void){
    BrDoc d;br_init(&d,0);
    char tag[1800]="<a href='";int n=len(tag);
    while(n<1700)tag[n++]='u';
    copystr(tag+n,"'>x</a>",sizeof tag-n);
    for(int i=0;i<1024&&!d.error;i++)br_feed(&d,tag,len(tag),0);
    CHECK(d.error&&d.string_bytes<=1024*1024&&d.nlinks>0&&d.nlinks<1024);
    CHECK(len(br_href(&d,d.nlinks-1))>1600);br_drop(&d);
}
static void image_fallback(void){
    BrDoc d;br_init(&d,0);
    const char *html="<a href='#k'><img src='ok.png' alt='ALTX'></a>";
    CHECK(br_feed(&d,html,len(html),1)&&br_layout(&d,48,0,1));
    br_image_size(&d,0,8,8);CHECK(br_layout(&d,48,0,1));
    int x,y,w,h;CHECK(br_image_box(&d,0,&x,&y,&w,&h));
    CHECK(br_link_at(&d,x+1,y+1)==0&&br_link_at(&d,x+w+1,y+1)==-1);
    br_draw(&d,0,64,0,0,0,-1);
    for(int i=0;i<48*64;i++)CHECK(canvas[i]==t.bg);
    br_image_size(&d,0,0,0);CHECK(br_layout(&d,48,0,1));
    br_draw(&d,0,64,0,0,0,-1);
    int painted=0;for(int i=0;i<48*64;i++)if(canvas[i]!=t.bg)painted++;
    CHECK(painted>0&&br_eq(d.text,"ALTX"));br_drop(&d);
}
int main(void){
    for(int k=1;k<=11;k++)exercise(k);
    exercise(8192);edges();incomplete();searching();wide();ref_budget();image_fallback();
    CHECK(!outstanding);
    for(int fault=1;fault<110;fault++){
        BrDoc d;br_init(&d,0);requests=0;fail_at=fault;
        br_feed(&d,article,len(article),1);br_layout(&d,48,0,1);
        // Even a partially laid out page accepts a later draw / tab / close.
        br_draw(&d,8,56,0,2,90,0);
        for(int i=0;i<d.nlinks;i++)CHECK(*br_href(&d,i));
        for(int i=0;i<d.nimages;i++)CHECK(*br_src(&d,i));
        (void)br_anchor(&d,"one");br_drop(&d);
        CHECK(!outstanding);
    }
    puts("reader model: streamed HTML/CSS, KMP, wide pan, selection, clipping, limits and allocation faults OK");
    return 0;
}
