// Read only the visible page. LIST order is RustFS directory order.
typedef struct {
    char name[56];
    struct {
        uint64_t directory, size;
    } info;
} Item;
static Item items[42];
static int sel, top, total, shown, busy, offset;
static int source = -1;
static uint64_t copied, amount;
static char backpath[512], target[512];
static void refresh(void) {
    offset = 0;
    int n = gui(27, 0, path, len(path), (uintptr_t)items);
    if (n < 0) {
        total = 0;
        status("Ошибка каталога");
        return;
    }
    total = n;
    sel = clamp(sel, 0, max(0, total - 1));
    top = min(top, max(0, total - shown));
    if (n > 42) {
        offset = top;
        if (top && gui(27, top, path, len(path), (uintptr_t)items) < 0) {
            total = 0;
            status("Ошибка каталога");
        }
        return;
    }
    for (int i = 1; i < n; i++)
        for (int j = i; j > 0; j--) {
            Item a = items[j - 1], b = items[j];
            int k = 0;
            while (a.name[k] && a.name[k] == b.name[k])
                k++;
            if (a.info.directory > b.info.directory ||
                (a.info.directory == b.info.directory &&
                 (unsigned char)a.name[k] <= (unsigned char)b.name[k]))
                break;
            items[j - 1] = b;
            items[j] = a;
        }
}
static void file_draw(void) {
    shown = max(1, (H - 134) / 29);
    sel = max(0, sel);
    top = max(0, min(top, sel));
    if (sel >= top + shown)
        top = sel - shown + 1;
    if (!modal && !busy)
        refresh();
    fill(0, 0, W, 45, t.term);
    button(10, 10, 28, "<", 0);
    button(44, 10, 28, "^", 0);
    label(85, 14, path, W - 8, t.text);
    int d = (W - 20) / 3;
    button(10, 53, d - 3, "+ Файл", 0);
    button(10 + d, 53, d - 3, "+ Папка", 0);
    button(10 + 2 * d, 53, d, "Копия", 0);
    txt(14, 86, "Имя", t.dim);
    txt(W - 79, 86, "Размер", t.dim);
    if (!total)
        txt(17, 128, "Пустая папка", t.dim);
    for (int i = 0; i < shown && top + i < total; i++) {
        Item *a = &items[i + top - offset];
        int y = 106 + 29 * i, hot = top + i == sel;
        if (hot) {
            fill(7, y, W - 14, 28, t.sel);
            fill(7, y, 3, 28, t.accent);
        }
        icon(17, y + 6, a->info.directory ? FILES : EDIT, a->info.directory ? t.accent : t.dim);
        label(43, y + 6, a->name, W - 83, t.text);
        if (a->info.directory)
            txt(W - 43, y + 6, "/", t.dim);
        else {
            uint64_t n = a->info.size;
            char *unit = " B";
            if (n >= 1024) {
                n = (n + 1023) / 1024;
                unit = " K";
            }
            if (n > 99999) {
                n /= 1024;
                unit = " M";
            }
            int k = num(W - 79, y + 6, n, t.dim);
            txt(k, y + 6, unit, t.dim);
        }
    }
    scroll(top, shown, total, 106, max(14, H - 140));
    foot("F2: язык   F6: имя   Del: удалить");
    if (busy) {
        fill(0, H - 30, W, 30, t.sel);
        int k = num(10, H - 23, copied * 100 / (amount ? amount : 1), t.accent);
        txt(k, H - 23, "%    Esc: отмена", t.text);
    }
}
static int selected(char *s) {
    if (sel >= total || sel < top || sel - top >= shown)
        return 0;
    return join(s, 512, path, items[sel - offset].name);
}
static void go(const char *p) {
    char tmp[512];
    if (!join(tmp, 512, p, p[len(p) - 1] == '/' ? "" : "/"))
        return;
    copystr(backpath, path, 512);
    copystr(path, tmp, 512);
    top = sel = 0;
}
static void finish_copy(int r) {
    close(source);
    source = -1;
    busy = 0;
    if (r < 0)
        call(SYS_SPOOL, 0, 0, 0, 0, 0);
    result(r);
}
static void copy_step(void) {
    char b[8192];
    int n = read(source, b, sizeof b);
    if (n < 0) {
        finish_copy(n);
        return;
    }
    if (!n && copied != amount) {
        finish_copy(-EIO);
        return;
    }
    int r = call(SYS_SPOOL, 3, (uintptr_t)b, n, 0, 0);
    if (r < 0) {
        finish_copy(r);
        return;
    }
    copied += n;
    if (copied == amount)
        finish_copy(call(SYS_SPOOL, 5, (uintptr_t)target, len(target), 0, 0));
}
static void file_action(int k) {
    char src[512], dst[512];
    FileInfo a;
    if (k >= MOVEFILE && !selected(src)) {
        status("Нет выбора");
        return;
    }
    if (k == DELETEFILE) {
        int r = stat(src, &a);
        if (!r)
            r = a.directory ? directory(src, 2) : unlink(src);
        result(r);
        return;
    }
    if (!*entry || !join(dst, 512, entry[0] == '/' ? "" : path, entry)) {
        status("Проверь имя");
        return;
    }
    if (stat(dst, &a) != -ENOENT) {
        result(-EEXIST);
        return;
    }
    if (k == MKDIR) {
        result(directory(dst, 1));
        return;
    }
    if (k == NEWFILE) {
        int fd = open(dst, O_WRITE | O_CREATE | O_EXCL);
        if (fd < 0) {
            result(fd);
            return;
        }
        close(fd);
        result(gui(25, 0, dst, len(dst), 0));
        return;
    }
    if (k == MOVEFILE) {
        result(call(SYS_RENAME, (uintptr_t)src, len(src), (uintptr_t)dst, len(dst), 1));
        return;
    }
    if (stat(src, &a) < 0 || a.directory) {
        status("Выбери обычный файл");
        return;
    }
    source = open(src, O_READ);
    if (source < 0) {
        result(source);
        return;
    }
    amount = a.size;
    copied = 0;
    copystr(target, dst, 512);
    busy = 1;
}
static void file_event(Event e) {
    if (busy) {
        if (e.t == KEY && e.a == 1) {
            finish_copy(-EINTR);
            status("Копирование отменено");
        } else
            copy_step();
        return;
    }
    int key = e.t == KEY ? e.a : 0;
    if (e.t == BUTTON)
        sel += e.d;
    if (click(e)) {
        if (e.b < 45)
            key = e.a < 44 ? 75 : 14;
        else if (e.b < 80)
            key = e.a < 10 + (W - 20) / 3 ? 49 : e.a < 10 + 2 * ((W - 20) / 3) ? 65 : 63;
        else if (e.b >= 106 && e.b < H - 28) {
            int i = top + (e.b - 106) / 29;
            if (i < total) {
                if (i == sel)
                    key = 28;
                sel = i;
            }
        }
    }
    if (key == 72)
        sel--;
    if (key == 80)
        sel++;
    if (key == 73)
        sel -= shown;
    if (key == 81)
        sel += shown;
    if (key == 14) {
        char buf[512];
        copystr(buf, path, 512);
        int n = len(buf) - 1;
        while (n && buf[n - 1] != '/')
            n--;
        buf[max(1, n)] = 0;
        go(buf);
    }
    if (key == 75 && *backpath)
        go(backpath);
    if (key == 28) {
        char s[512];
        FileInfo a;
        if (selected(s) && !stat(s, &a)) {
            if (a.directory)
                go(s);
            else
                result(gui(25, 0, s, len(s), 0));
        }
    }
    if (key == 49)
        dialog(NEWFILE, "Имя файла", 0);
    if (key == 65)
        dialog(MKDIR, "Новая папка", 0);
    if (key == 64)
        dialog(MOVEFILE, "Переместить или переименовать", 0);
    if (key == 63)
        dialog(COPYFILE, "Копировать в", 0);
    if (key == 83 && total)
        dialog(DELETEFILE, "Удалить выбранный объект?", 0);
}
