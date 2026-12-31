// Ring 3, disposable image. Exercise delegated directory and file access.
#include "rustos.h"
#define CHECK(cond) do { if (!(cond)) return __LINE__; } while (0)
#define DOC "/grant/doc"
#define PROG "/bin/dir-grant"
static const char file[] = PROG "\0file";
static const char dir[] = PROG "\0dir";

int app_main(int argc, char **argv, char **env) {
    (void)env;
    char data[64];
    if (argc == 1) {
        CHECK(directory("/grant", 1) == 0);
        int fd = open("/granted", O_CREATE | O_WRITE);
        CHECK(fd >= 0 && close(fd) == 0);
        int child = spawn_limited(dir, sizeof dir, CAP_DIR | CAP_WRITE | CAP_CREATE, "/grant");
        CHECK(child > 0);
        int code = wait(child);
        if (code) {
            print("FAIL dir-grant line ");
            number(code);
            print("\n");
            return 1;
        }
        print("PASS directory grant\n");
        return 0;
    }
    if (argv[1][0] == 'f') {
        CHECK(rights() == CAP_FILE);
        CHECK(read(0, data, 1) == -EBADF);
        CHECK(open(DOC, O_WRITE) == -EACCES);
        CHECK(list("/grant", 0, data, sizeof data) == -EACCES);
        CHECK(spawn_limited(dir, sizeof dir, CAP_DIR, "/grant") == -EACCES);
        int fd = open(DOC, O_READ);
        CHECK(fd >= 0 && read(fd, data, 1) == 1 && data[0] == 'x');
        return 0;
    }
    CHECK(rights() == (CAP_DIR | CAP_WRITE | CAP_CREATE));
    CHECK(open("/granted", O_READ) == -EACCES);
    CHECK(open("/grant/../granted", O_READ) == -EACCES);
    CHECK(open("/grant//doc", O_READ) == -EACCES);
    CHECK(spawn_limited(file, sizeof file, CAP_FILE, "/granted") == -EACCES);
    int fd = open(DOC, O_CREATE | O_WRITE);
    CHECK(fd >= 0 && write(fd, "x", 1) == 1 && close(fd) == 0);
    CHECK(list("/grant", 0, data, sizeof data) > 0);
    CHECK(open(DOC, O_READ) == 0);
    int child = spawn_limited(file, sizeof file, CAP_FILE, DOC);
    CHECK(child > 0);
    return wait(child);
}
