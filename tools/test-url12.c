#include <stdio.h>
#include <string.h>
#include <assert.h>
#include "../sdk/desktop/url12.h"
#include "../sdk/desktop/help12.h"
static int total;
static void check(const char *base,const char *link,const char *want) {
    char out[2048]={0};
    int ok=url12(out,sizeof out,base,link);
    if (want ? !ok || strcmp(out,want) : ok) {
        fprintf(stderr,"%s + %s => %s, expected %s\n",base,link,out,want?want:"blocked");
        assert(0);
    }
    if(want) assert(!url12(out,strlen(want),base,link));
    total++;
}
int main(void){
    const char *b="https://docs.test:443/a/b?p=2#x";
    check(b,"../c","https://docs.test:443/c");
    check(b,"./z/../c","https://docs.test:443/a/c");
    check(b,"/a/../../c","https://docs.test:443/c");
    check(b,"?q=1","https://docs.test:443/a/b?q=1");
    check(b,"#копия","https://docs.test:443/a/b?p=2#копия");
    check(b,"//HOST.test/page","https://host.test/page");
    check(b,"http://site",0); check(b,"help:keys.html",0);
    check(b,"file:///bin/net",0); check(b,"javascript:alert(1)",0);
    check(b,"a\nb",0); check(b,"https://user@example.com",0);
    check(b,"https://:443",0); check(b,"https://host:99999/",0);
    check(b,"data:text/plain,x",0); check(b,"/a b/я","https://docs.test:443/a%20b/%D1%8F");
    check("https://a","x","https://a/x");
    check("http://x/","HTTPS://A","https://a/");
    check("help:index.html","./files.html#copy","help:files.html#copy");
    check("help:index.html","//remote",0);
    check("/tmp/doc.html","other",0); check("/tmp/doc.html","#x","/tmp/doc.html#x");
    check("","https://abc/a/.","https://abc/a/");
    check("","https://abc/dir/?a=../","https://abc/dir/?a=../");
    assert(help12("help:files.html") && !help12("help:/guide.txt"));
    printf("PASS %d URL cases and bundled help\n",total);
}
