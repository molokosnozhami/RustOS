// Layout v2: fixed-size records, no application arguments, paths or grants.
// Stream through a bounded cache; the cache size is not a limit on windows.
typedef struct {
    uint32_t value;
    uint8_t tag, x, y, flags;
} LayoutRecord;
_Static_assert(sizeof(LayoutRecord) == 8, "layout record width");
enum { DESK_RECORD = 1, WINDOW_RECORD = 2, END_RECORD = 3 };
static const char workspace_path[] = "/desktop.layout";
static const uint32_t layout_version = 0x32534f52; // ROS2
typedef struct {
    LayoutRecord block[256];
    int count;
    uint32_t check;
} LayoutIO;

// Accidental corruption detector, not authentication.
static uint32_t update_check(uint32_t sum, const LayoutRecord *item) {
    const uint8_t *bytes = (const uint8_t *)item;
    for (size_t i = 0; i < sizeof *item; i++)
        sum = (sum ^ bytes[i]) * 16777619u;
    return sum;
}
static int append_layout(LayoutIO *io, LayoutRecord item) {
    io->block[io->count++] = item;
    io->check = update_check(io->check, &item);
    size_t bytes = io->count * sizeof item;
    if (bytes < sizeof io->block && item.tag != END_RECORD)
        return 1;
    io->count = 0;
    return call(SYS_SPOOL, 3, (uintptr_t)io->block, bytes, 0, 0) == (long)bytes;
}

static void save_workspace(void) {
    remember();
    LayoutIO io = {.check = layout_version};
    for (Workspace *w = spaces; w; w = w->next) {
        LayoutRecord layout = {w->id, DESK_RECORD, w->split_pct, w->ratio_pct,
                               w->horizontal | (w->maximized << 1) | ((w->id == desk) << 2)};
        if (!append_layout(&io, layout))
            goto failed;
        for (Frame *a = frames; a; a = a->next) {
            if (a->desk != w->id || a->picker)
                continue;
            int type = a->type;
            if (type == VIEWER)
                type = EDIT;
            if (type > WEB)
                continue;
            LayoutRecord slot = {type, WINDOW_RECORD, 0, 0, a->hidden | ((w->selected == a) << 1)};
            if (!append_layout(&io, slot))
                goto failed;
        }
    }
    if (!append_layout(&io, (LayoutRecord){io.check, END_RECORD, 0, 0, 0}) ||
        call(SYS_SPOOL, 4, (uintptr_t)workspace_path, sizeof workspace_path - 1, 0, 0) < 0)
        goto failed;
    warn("Раскладка сохранена");
    return;
failed:
    call(SYS_SPOOL, 0, 0, 0, 0, 0);
    warn("Ошибка записи раскладки");
}

// Two passes on one read lease. Validate the entire stream before creating
// even the first client. No access to editor paths, including in older files.
static int load_layout(int fd, int apply) {
    LayoutIO io = {.check = layout_version};
    Workspace *current = 0, *active = 0;
    int previous = -1, selected = 0, active_count = 0, loaded = 0;
    for (;;) {
        int n = read(fd, io.block, sizeof io.block);
        if (n <= 0 || n % (int)sizeof(LayoutRecord))
            return 0;
        for (int i = 0; i < n / (int)sizeof(LayoutRecord); i++) {
            LayoutRecord item = io.block[i];
            if (item.tag == END_RECORD) {
                if (active_count != 1 || item.value != io.check || item.x || item.y || item.flags ||
                    (i + 1) * (int)sizeof item != n || read(fd, io.block, 1) != 0)
                    return 0;
                if (apply) {
                    activate(active);
                    print("workspace restored: ");
                    number(desk + 1);
                    print(" windows=");
                    number(loaded);
                    print("\n");
                }
                return 1;
            }
            io.check = update_check(io.check, &item);
            if (item.tag == DESK_RECORD) {
                if (item.value >= INT32_MAX || (int)item.value <= previous || item.flags > 7 ||
                    item.x < 32 || item.x > 68 || item.y < 32 || item.y > 68)
                    return 0;
                previous = item.value;
                selected = 0;
                if ((item.flags & 4) && ++active_count > 1)
                    return 0;
                if (apply) {
                    desk = previous;
                    current = workspace(desk, 1);
                    if (!current)
                        return 0;
                    current->split_pct = item.x;
                    current->ratio_pct = item.y;
                    current->horizontal = item.flags & 1;
                    current->maximized = !!(item.flags & 2);
                    if (item.flags & 4)
                        active = current;
                }
            } else if (item.tag == WINDOW_RECORD) {
                if (previous < 0 || item.value > WEB || item.x || item.y || item.flags > 2 ||
                    ((item.flags & 2) && selected++))
                    return 0;
                if (!apply)
                    continue;
                int type = item.value;
                if (type == EDIT)
                    type = VIEWER; // empty restricted viewer; user chooses again
                if (!launch(type, 0))
                    continue;
                loaded++;
                restored->hidden = item.flags & 1;
                if (item.flags & 2)
                    current->selected = restored;
            } else
                return 0;
        }
    }
}
static int restore_workspace(void) {
    int fd = open(workspace_path, O_READ);
    if (fd < 0)
        return 0;
    if (!load_layout(fd, 0) || seek(fd, 0, 0) < 0) {
        close(fd);
        warn("Повреждённая раскладка");
        return 0;
    }
    spaces = 0;
    unused = &initial;
    restoring = 1;
    int ok = load_layout(fd, 1);
    restoring = 0;
    restored = 0;
    close(fd);
    if (!ok) {
        warn("Не удалось восстановить всё");
        if (spaces)
            activate(spaces);
        else {
            spaces = &initial;
            unused = 0;
            desk = 0;
        }
        // Never duplicate clients already launched after a successful validation.
        return frames != 0;
    }
    return 1;
}
