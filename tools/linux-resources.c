// Native RustOS supervisor for an ordinary Linux read/denial probe.
// The only inspected files here are fixtures on the runner's disposable disk.
#include "common.h"
#define SELF "/bin/limits14"
#define CHECK(e) do { if (!(e)) return __LINE__; } while (0)
static const char envp[]="LC_ALL=C";
static const char launch[]="/bin/access14\0/allow14\0/allow14-other";
static int prepare14(void) {
    return call(SYS_LINUX_PREPARE, (uintptr_t)launch, sizeof launch,
            (uintptr_t)envp, sizeof envp, 0);
}
static int limited(int noexec) {
    CHECK(rights()==(CAP_FILE|(noexec?CAP_NOEXEC:0)));
    int p=prepare14();
    if(noexec) { CHECK(p==-EACCES); return 0; }
    CHECK(p>0);
    CHECK(group(p,2)==0);
    int status=wait(p);
    if(status) return 100+status;
    return 0;
}
static int narrow(void) {
    const char yes[]=SELF "\0y", no[]=SELF "\0n";
    for (int i=0;i<2;i++){
        int id=spawn_limited(i?no:yes,sizeof yes,CAP_FILE|(i?CAP_NOEXEC:0),"/allow14");
        CHECK(id>0);
        int result=wait(id);
        if(result) {
            print("restricted exit="); number(result); print("\n");
            return __LINE__;
        }
    }
    return 0;
}
static int pressure(void) {
    // Deplete real physical pages. There must still be enough to return
    // through the current native caller; do not destroy any live process.
    uint64_t before[16], after[16], held[16];
    CHECK(info(0,0,before)>=0);
    long total=0;
    for (long step=1024;step;step/=2) {
        while(pages(step)>=0) total+=step;
    }
    CHECK(info(0,0,held)>=0);
    int trials=0,unexpected=0;
    for(int i=0;i<8;i++){
        int p=prepare14();
        if(p>0){group(p,4); wait(p);unexpected=p;break;}
        if(p!=-ENOMEM){unexpected=p;break;}
        trials++;
    }
    CHECK(pages(-total)>=0);
    CHECK(info(0,0,after)>=0);
    print("held pages=");number(total);print(" free KiB=");number(held[1]);
    print(" refused=");number(trials);
    if(unexpected){print(" unexpected=");number(unexpected<0?-unexpected:unexpected);}
    print("\n");
    CHECK(trials==8 && before[1]==after[1]);
    return 0;
}
int app_main(int argc,char **argv,char **env){
    (void)env;
    if(argc==2)return limited(argv[1][0]=='n');
    int r=narrow();
    if(!r)r=pressure();
    for(int i=0;!r && i<12;i++)r=narrow();
    if(r){print("FAIL resources line=");number(r);print("\n");return 1;}
    print("PASS Linux: scoped read, denied neighbor and write, NOEXEC, OOM and reuse\n");
    return 0;
}
