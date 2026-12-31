// Test-only replacement on a disposable disk. Keep the actual Files, picker,
// WM, editor and terminal; replace ONLY the WEB event handler to probe its ABI.
#define app_main stock_tiles
#include "../sdk/desktop/tiles.c"
#undef app_main
#include "../sdk/desktop/bookmark12.h"
#define CHECK(v) do { if (!(v)) { print("FAIL browser grant line="); number(__LINE__); print("\n"); return 71; } } while (0)
static const char command[] = "echo explicit >> /line\n";
static const char favorite[] = "https://example.test/one\n";
int app_main(int argc, char **argv, char **env) {
    if (argc != 3 || argv[1][0] != '0'+WEB)
        return stock_tiles(argc, argv, env);
    char b[256];
    const char *selected = argv[2];
    CHECK(title("Browser ABI probe") >= 0);
    CHECK(rights() == (CAP_BROWSER | CAP_CLIP | (*selected ? CAP_FILE : 0)));
    CHECK(open("/guide.txt", O_READ) == -EACCES);
    CHECK(call(SYS_SOCKET, 0, 0, 0, 0, 0) == -EACCES && tty(0, 0) == -EACCES);
    CHECK(call(SYS_PREPARE, (uintptr_t)"/bin/sh", 8, 0, 0, 0) == -EACCES);
    CHECK(call(SYS_PREPARE, (uintptr_t)"/bin/sh", 8, 0, 0, UINT64_MAX - 1) == -EACCES);
    CHECK(call(SYS_PREPARE, (uintptr_t)"/bin/net", 9, 0, 0, UINT64_MAX) == -EACCES);
    CHECK(spawn("/bin/sh", 8) == -EACCES);
    CHECK(gui(25, 0, "%/guide.txt", 11, 0) == -EACCES);
    CHECK(gui(52, 0, "/guide.txt", 10, 0) == -EACCES);
    CHECK(gui(62, 0, 0, 0, 0) == 0 && gui(62, 1, 0, 0, 0) == -EACCES);
    CHECK(call(SYS_SPOOL, 3, (uintptr_t)"x", 1, 0, 0) == -EACCES);
    CHECK(gui(23, 0, "x", 1, 0) == -EACCES && gui(24, 0, b, sizeof b, 0) == -EACCES);
    if (*selected) {
        int fd = open(selected, O_READ);
        CHECK(fd >= 0 && read(fd, b, 1) == 1 && b[0] == '<');
        CHECK(open(selected, O_WRITE) == -EACCES);
        close(fd);
        print("PASS single-file browser grant\n");
    }
    // Both helpers are exercised with and without a local file grant.
    for (int net = 0; net <= 1; ++net) {
        const char raster[] = "/bin/raster";
        const char stream[] = "/bin/net\0--stream\0https://example.test/";
        int id = call(SYS_PREPARE, (uintptr_t)(net ? stream : raster),
                      net ? sizeof stream : sizeof raster, 0, 0, net ? UINT64_MAX : UINT64_MAX - 1);
        CHECK(id > 0);
        int fd = call(SYS_CONNECT, 0, id, 0, 0, 0);
        CHECK(fd >= 0 && group(id,2) == 0 && read(fd,b,1) == 1 && b[0] == 'Y');
        CHECK(wait(id) == 0 && close(fd) == 0);
    }
    print(*selected ? "PASS no helper inherits the grant\n" : "PASS isolated workers\n");
    while (1) {
        Event e = {0};
        CHECK(gui(21, 0, &e, 0, UINT64_MAX) >= 0);
        if (e.t == CLOSE) return 0;
        if (e.t != KEY || !(e.c & CTRL)) continue;
        if (e.a == 46) {
            CHECK(gui(23, 0, command, sizeof command-1, 0) == sizeof command-1);
            CHECK(gui(23, 0, "x", 1, 0) == -EACCES);
            print("PASS gesture allows a single copy\n");
        } else if (e.a == 47) {
            CHECK(gui(24, 0, b, sizeof b, 0) == sizeof command-1);
            for (unsigned j = 0; j < sizeof command - 1; ++j) CHECK(b[j] == command[j]);
            CHECK(gui(24, 0, b, sizeof b, 0) == -EACCES);
            print("PASS gesture allows a single paste\n");
        } else if (e.a == 32) {
            CHECK(bookmark12_read(b, sizeof b) == 0);
            uint64_t before = bookmark12_revision;
            CHECK(bookmark12_write("\xff", 1) == -EINVAL);
            CHECK(bookmark12_write("a\rb", 3) == -EINVAL);
            CHECK(bookmark12_write(favorite, sizeof favorite-1) == 0);
            bookmark12_revision = before;
            CHECK(bookmark12_write("", 0) == -EBUSY);
            CHECK(bookmark12_read(b, sizeof b) == sizeof favorite-1);
            for (unsigned j = 0; j < sizeof favorite - 1; ++j) CHECK(b[j] == favorite[j]);
            print("PASS scoped bookmarks reject stale save\n");
        } else if (e.a == 24)
            CHECK(gui(25, 0, "~", 1, 0) == 0);
    }
}
