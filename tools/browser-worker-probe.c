// Installed as /bin/raster and /bin/net ONLY on a throwaway test copy.
#include "rustos.h"
int app_main(int argc, char **argv, char **env) {
    (void)env;
    int net = argc == 3 && argv[1][0] == '-';
    if (rights() != (CAP_NOEXEC | (net ? CAP_NET : 0)) ||
        tty(0,0) != -EACCES || read(0,0,0) != -EBADF ||
        dup(2) != -EBADF || open("/guide.txt", O_READ) != -EACCES ||
        open("/00grant.HTML", O_READ) != -EACCES ||
        spawn("/bin/sh",8) != -EACCES || call(SYS_GUI,23,0,0,0,0) != -EACCES ||
        call(SYS_GUI,62,0,0,0,0) != -EACCES || call(SYS_GUI,63,0,0,0,0) != -EACCES ||
        (!net && (call(SYS_SOCKET,0,0,0,0,0) != -EACCES || pages(2049) != -ENOMEM)))
        return 73;
    return write(1, "Y", 1) == 1 ? 0 : 74;
}
