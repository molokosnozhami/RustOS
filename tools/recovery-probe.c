// Run real editor paths as independent compositor children. The driver
// substitutes deterministic input for typing hundreds of thousands of keys.
#define app_main tiles_main
#include "desktop/tiles.c"
#undef app_main
#define CHECK(e)                                                                                   \
    do {                                                                                           \
        if (!(e)) {                                                                                \
            print("FAIL recovery line ");                                                          \
            number(__LINE__);                                                                      \
            print("\n");                                                                           \
            return 1;                                                                              \
        }                                                                                          \
    } while (0)
int app_main(int argc, char **argv, char **env) {
    (void)argc;
    (void)env;
    CHECK(title("Recovery probe") >= 0);
    CHECK(surface(320, 180));
    char mode = argv[0][len(argv[0]) - 1];
    static char data[8192];
    uint64_t disk[16];
    if (mode == 'l') {
        Recovery r;
        while (gui(40, 0, &r, sizeof r, 0) < 0 || r.bytes <= (513L << 20))
            sleep_ms(50);
        int reserve = open("/reserve", O_CREATE | O_EXCL | O_WRITE);
        CHECK(reserve >= 0);
        do {
            CHECK(write_all(reserve, data, sizeof data) == 0);
            CHECK(info(1, 0, disk) >= 0);
        } while (disk[1] >= 24);
        close(reserve);
        sleep_ms(1200);
        CHECK(unlink("/reserve") == 0);
        return 0;
    }
    if (mode == 'g') {
        CHECK(edit_open("/huge") == 0 && length == (513L << 20));
        int64_t pos[] = {0, 8191, length / 2, length - 2};
        for (int i = 0; i < 4; i++) {
            anchor = pos[i];
            cursor = anchor + 2;
            change("Я", 2);
            CHECK(cursor == pos[i] + 2 && length == (513L << 20));
        }
        edit_draw();
        publish(0, 0, W, H);
        CHECK(gui(35, 0, 0, 0, 0) > 0);
        print("Saving 513 MiB\n");
        CHECK(save_doc());
        CHECK(byteat(0) == 0xd0);
        cursor = anchor = length - 4;
        for (int i = 0; i < 8192; i++)
            data[i] = 'z';
        change(data, sizeof data);
        change(data, sizeof data);
        CHECK(length == (513L << 20) + 16384);
        CHECK(gui(35, 0, 0, 0, 0) > 0);
        do {
            sleep_ms(20);
            CHECK(info(1, 0, disk) >= 0);
        } while (disk[1] >= 24);
        CHECK(gui(33, 0, 0, 0, 0) == -ENOSPC);
        print("PASS safe refusal\n");
        do {
            sleep_ms(50);
            CHECK(info(1, 0, disk) >= 0);
        } while (disk[1] < 40);
        CHECK(save_doc());
        print("PASS 513 MiB saved\n");
        return 0;
    }
    char p[] = "/doc-a";
    p[5] = mode;
    int fd = open(p, O_WRITE | O_EXCL | O_CREATE);
    CHECK(fd >= 0);
    close(fd);
    CHECK(edit_open(p) == 0);
    for (int i = 0; i < 8192; i++)
        data[i] = mode;
    for (int i = 0; i < 16; i++) {
        change(data, sizeof data);
        sleep_ms(10);
    }
    CHECK(length == 131072 && gui(34, 0, 0, 0, 0) > 0);
    edit_draw();
    publish(0, 0, W, H);
    while ((uint64_t)time_ms() < due)
        sleep_ms(50);
    checkpoint();
    CHECK(point > 0);
    change("!", 1);
    print(mode == 'a' ? "PASS checkpoint A\n" : "PASS checkpoint B\n");
    for (;;)
        sleep_ms(1000);
}
