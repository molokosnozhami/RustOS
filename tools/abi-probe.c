// Runs in Ring 3, not as a host test.
#include "rustos.h"
#define CHECK(expr) do { if (!(expr)) return fail("FAIL " #expr "\n"); } while (0)
static volatile uint64_t initialized = 0x1234abcd;
static volatile unsigned char bss[9461];
static __attribute__((noinline)) int nested(int n) {
    volatile uint64_t local[64];
    local[n] = n;
    return n == 0 ? 0 : nested(n-1) + local[n];
}

int app_main(int argc, char **argv, char **envp) {
    CHECK(argc >= 1 && argv[argc] == 0 && envp[0][0] == 'P' && envp[1] == 0);
    CHECK(((uintptr_t)(argv-1) & 15) == 0);
    CHECK(initialized == 0x1234abcd && nested(12) == 78);
    for (size_t i = 0; i < sizeof bss; ++i) CHECK(bss[i] == 0);
    bss[7000] = 77;
    initialized = 3;
    if (argc > 1) {
        if (argv[1][0] == 'p') {
            CHECK(wait_any(&(WaitSource){1, WAIT_WRITE}, 1, 0) == 1);
            return write(1, "X", 1) == 1 ? 0 : 1;
        }
        if (argv[1][0] == 'f') { __asm__ volatile ("ud2"); }
        if (argv[1][0] == 'x') {
            exec("hello\0exec-ok",sizeof("hello\0exec-ok"));
            return 90;
        }
        CHECK(open("/./lease",O_WRITE|O_TRUNC) == -EBUSY);
        CHECK(rename("/lease","/other") == -EBUSY);
        CHECK(unlink("/lease") == -EBUSY);
        CHECK(sleep_ms(30) == 0);
        return 37;
    }
    CHECK(call(999,0,0,0,0,0) == -ENOSYS);
    CHECK(read(99,0,1) == -EBADF && close(999) == -EBADF);
    CHECK(write(1,0,0) == 0 && write(1,(void *)-2,5) == -EFAULT);
    CHECK(write(1,(void *)0x100000,1) == -EFAULT);
    CHECK(open("/boot/kernel.elf",O_WRITE) == -EACCES);
    int busy = open("/bin/hello",O_WRITE);
    CHECK(busy == 3 && spawn("hello",sizeof("hello")) == -EBUSY);
    CHECK(close(busy)==0);
    CHECK(exec("/bin/bad",sizeof("/bin/bad")) == -ENOEXEC);
    CHECK(spawn("/absent",sizeof("/absent")) == -ENOENT);
    CHECK(pages(-1) == -EINVAL);
    int64_t base = pages(2);
    CHECK(base > 0 && pages(0) == base+8192);
    char *ptr = (char *)base;
    CHECK(ptr[0] == 0 && ptr[8191] == 0);
    int fd = open("/lease",O_WRITE|O_CREATE|O_TRUNC|O_READ);
    CHECK(fd == 3 && write(fd,"abc",3) == 3);
    int other = dup(fd);
    CHECK(other == 4 && seek(other,0,0) == 0);
    CHECK(read(fd,ptr+8191,3) == -EFAULT);
    CHECK(read(fd,(void *)app_main,1) == -EFAULT);
    CHECK(read(fd,ptr+4095,3) == 3 && ptr[4095] == 'a' && ptr[4097] == 'c');
    CHECK(read(other,ptr,1) == 0 && seek(fd,-2,2) == 1);
    CHECK(write(other,"Z",1) == 1 && close(fd) == 0 && close(other) == 0);
    fd = open("/lease",O_WRITE|O_APPEND);
    CHECK(fd == 3 && seek(fd,0,0) == 0 && write(fd,"!",1) == 1 && close(fd) == 0);
    CHECK(pages(-1) == base+8192 && write(1,ptr+4095,2) == -EFAULT);
    CHECK(pages(-1) == base+4096 && pages(0) == base);
    char buf[64];
    FileInfo info;
    CHECK(getcwd(buf,sizeof buf) == 1 && buf[0] == '/');
    CHECK(list("/bin",0,buf,sizeof buf)>0 && list("/bin",1000,buf,sizeof buf)==0);
    CHECK(stat("/lease",&info)==0 && !info.directory && info.size==4);
    fd = open("/lease",O_READ);
    CHECK(read(fd,buf,4) == 4 && buf[1]=='Z' && buf[3]=='!');
    int64_t start = time_ms();
    const char child[] = "/bin/probe\0child";
    int a = spawn(child,sizeof child), b = spawn(child,sizeof child);
    CHECK(a>0 && b>0 && a!=b && a!=pid());
    WaitSource events[] = {{a, WAIT_CHILD}, {0, WAIT_CHILD}};
    CHECK(wait_any(events, 33, 0) == -E2BIG);
    CHECK(wait_any((void *)-1, 1, 0) == -EFAULT);
    CHECK(wait_any(&(WaitSource){999, WAIT_READ}, 1, 0) == -EBADF);
    CHECK(wait_any(&(WaitSource){0, 99}, 1, 0) == -EINVAL);
    CHECK(wait_any(NULL, 0, start+30) == 0 && time_ms() >= start+30);
    CHECK(wait_any(events, 1, start+5000) == 1);
    CHECK(wait_any(events, 2, 0) == 3);
    CHECK(wait(a)==37 && wait(b)==37 && wait(a)==-ECHILD);
    CHECK(time_ms()>=start+30);
    const char sender[] = "/bin/probe\0pipe", env[] = "PATH=/bin";
    int child_pid = call(SYS_PREPARE, (uintptr_t)sender, sizeof sender, (uintptr_t)env, sizeof env, 0);
    CHECK(child_pid > 0);
    int pipe = call(SYS_CONNECT, 0, child_pid, 0, 0, 0);
    CHECK(pipe >= 0);
    WaitSource pair[] = {{pipe, WAIT_READ}, {child_pid, WAIT_CHILD}};
    CHECK(wait_any(pair, 2, 0) == 0);
    CHECK(group(child_pid, 2) == 0);
    CHECK(wait_any(pair, 2, time_ms()+5000) > 0);
    CHECK(wait(child_pid) == 0 && read(pipe, buf, 1) == 1 && buf[0] == 'X');
    CHECK(wait_any(pair, 1, 0) == 1 && read(pipe, buf, 1) == 0 && close(pipe) == 0);
    CHECK(initialized==3 && bss[7000]==77);
    CHECK(close(fd)==0 && unlink("/lease")==0);
    CHECK(open("/bin/hello",O_READ)==3); // closed automatically on exit
    print("PASS ABI data bss stack calls memory fds child wait\n");
    return 23;
}
