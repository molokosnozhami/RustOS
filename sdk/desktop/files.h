// Read only the visible page. LIST order is RustFS directory order.
typedef struct {
    char name[56];
    struct {
        uint64_t directory, size;
    } info;
} Item;
static Item items[42];
enum { COPYING = 1, FINDING, LISTING };
static int resumed;
static void unpack_name(char *dst, const char *src) {
    // All 56 bytes can be occupied, even for a directory.
    for (int i = 0; i < 56; i++)
        dst[i] = src[i];
    dst[56] = 0;
}
static int sel, top, total, shown, busy, offset;
static int source = -1;
static uint64_t copied, amount;
static char backpath[512], target[512];
// Keep the previous page intact until the scan commits. A second page
// holds the first 42 entries in case the new directory fits and needs sorting.
static Item first_page[42], pending_page[42];
static int scanned, wanted, found, reload = 1, scan_percent;
static void sort_items(int n) {
    for (int i = 1; i < n; i++)
        for (int j = i; j > 0; j--) {
            Item a = items[j - 1], b = items[j];
            int k = 0;
            while (k < 55 && a.name[k] && a.name[k] == b.name[k])
                k++;
            if (a.info.directory > b.info.directory ||
                (a.info.directory == b.info.directory &&
                 (unsigned char)a.name[k] <= (unsigned char)b.name[k]))
                break;
            items[j - 1] = b;
            items[j] = a;
        }
}
static int name_match(const char *name) {
    for (int j = 0; j < 56 && name[j]; j++) {
        int k = 0;
        while (j + k < 56 && entry[k] && name[j + k] == entry[k])
            k++;
        if (!entry[k])
            return 1;
    }
    return 0;
}
static void scan_begin(int kind) {
    busy = kind;
    reload = resumed = scanned = scan_percent = 0;
    wanted = top;
    found = -1;
}
static void scan_cancel(void) {
    gui(61, 2, 0, 0, 0);
    status(busy == FINDING ? "Поиск отменён" : "Чтение отменено · F4: обновить");
    busy = 0;
}
static void scan_step(void) {
    Item batch[42];
    int r = gui(61, resumed, path, len(path), (uintptr_t)batch);
    resumed = 1;
    if (r < 0) {
        busy = 0;
        status("Каталог изменён или недоступен · F4");
        return;
    }
    scan_percent = r >> 16;
    for (int i = 0; i < (r & 255); i++, scanned++) {
        if (scanned < 42)
            first_page[scanned] = batch[i];
        if (busy == FINDING && found < 0 && name_match(batch[i].name))
            wanted = found = scanned;
        if (scanned >= wanted && scanned - wanted < 42)
            pending_page[scanned - wanted] = batch[i];
    }
    if (!(r & 256))
        return;

    int search = busy == FINDING;
    busy = 0;
    // The total, matched row and metadata all come from this same scan.
    // Never use the previous total to reject a newly grown directory.
    total = scanned;
    sel = clamp(sel, 0, max(0, total - 1));
    if (total <= 42 || wanted >= total) {
        offset = top = 0;
        for (int i = 0; i < min(total, 42); i++)
            items[i] = first_page[i];
        if (total <= 42)
            sort_items(total);
        else
            sel = 0;
    } else {
        offset = top = wanted;
        for (int i = 0; i < min(total - wanted, 42); i++)
            items[i] = pending_page[i];
    }
    if (search) {
        if (total <= 42) {
            found = -1;
            for (int i = 0; i < total && found < 0; i++)
                if (name_match(items[i].name))
                    found = i;
        }
        if (found >= 0)
            sel = found;
        status(found < 0 ? "Нет совпадений" : "Найдено");
    }
}
static int file_movie(const char *s) {
    int n = len(s);
    return n >= 4 && (s[n-1] | 32) == 'g' && (
        (s[n-4] == '.' && (s[n-3] | 32) == 'm' && (s[n-2] | 32) == 'p') ||
        (n >= 5 && s[n-5] == '.' && (s[n-4] | 32) == 'm' &&
         (s[n-3] | 32) == 'p' && (s[n-2] | 32) == 'e'));
}
static int file_html(const char *s) {
    int n = len(s);
    // Compare the entire last suffix in ASCII only; names remain UTF-8.
    if (n >= 5 && s[n-5] == '.' && (s[n-1] | 32) == 'l')
        --n;
    return n >= 4 && s[n-4] == '.' && (s[n-3] | 32) == 'h' &&
           (s[n-2] | 32) == 't' && (s[n-1] | 32) == 'm';
}
static void file_draw(void) {
    shown = clamp((H - 134) / 29, 1, 42);
    sel = clamp(sel, 0, max(0, total - 1));
    top = max(0, min(top, sel));
    if (sel >= top + shown)
        top = sel - shown + 1;
    if (!modal && !busy &&
        (reload || top < offset || min(top + shown, total) > offset + 42)) {
        scan_begin(LISTING);
        scan_step();
    }
    if (busy || modal)
        top = max(offset, min(top, offset + 42 - shown));
    if (sel >= top + shown && !busy && !modal)
        top = sel - shown + 1;
    fill(0, 0, W, 45, t.term);
    button(10, 10, 28, "<", 0);
    button(44, 10, 28, "^", 0);
    label(85, 14, path, W - 8, t.text);
    int d = (W - 20) / 3;
    if (picking)
        picker_buttons();
    else {
        button(10, 53, d - 3, "+ Файл", 0);
        button(10 + d, 53, d - 3, "+ Папка", 0);
        button(10 + 2 * d, 53, d, "Копия", 0);
    }
    txt(14, 86, "Имя", t.dim);
    txt(W - 79, 86, "Размер", t.dim);
    if (!total && !busy)
        txt(17, 128, "Пустая папка", t.dim);
    for (int i = 0; i < shown && top + i < total; i++) {
        Item *a = &items[i + top - offset];
        int y = 106 + 29 * i, hot = top + i == sel;
        if (hot) {
            fill(7, y, W - 14, 28, t.sel);
            fill(7, y, 3, 28, t.accent);
        }
        char name[57];
        unpack_name(name, a->name);
        icon(17, y + 6, a->info.directory ? FILES : file_movie(name) ? PLAYER : file_html(name) ? WEB : EDIT,
             a->info.directory ? t.accent : t.dim);
        label(43, y + 6, name, W - 83, t.text);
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
    foot(picking == '=' ? "Tab: имя копии   Esc: отмена"
         : picking ? "Enter: открыть   Esc: отмена" : "F3:поиск F4:обновить F6:имя Del");
    if (busy) {
        fill(0, H - 30, W, 30, t.sel);
        txt(10, H - 23, busy == FINDING ? "Поиск" : busy == LISTING ? "Папка" : "Копия", t.text);
        int percent = busy != COPYING ? scan_percent : amount ? (int)(copied * 100 / amount) : 0;
        fill(0, H - 30, W * percent / 100, 2, t.accent);
        int k = num(64, H - 23, percent, t.accent);
        txt(k, H - 23, "%    Esc: отмена", t.text);
    }
}
static int selected(char *s) {
    if (sel >= total || sel < top || sel - top >= shown)
        return 0;
    char name[57];
    unpack_name(name, items[sel - offset].name);
    return join(s, 512, path, name);
}
static void go(const char *p) {
    char tmp[512];
    if (!join(tmp, 512, p, p[len(p) - 1] == '/' ? "" : "/"))
        return;
    copystr(backpath, path, 512);
    copystr(path, tmp, 512);
    offset = total = top = sel = 0;
    reload = 1;
}
static void finish_copy(int r) {
    close(source);
    source = -1;
    busy = 0;
    reload = r >= 0;
    if (r < 0) {
        int cleanup = call(SYS_SPOOL, 0, 0, 0, 0, 0);
        if (cleanup < 0)
            r = cleanup;
    }
    if (r == -EINTR) {
        status("Копирование отменено");
        return;
    }
    result(r);
}
static void copy_step(void) {
    char b[8192];
    int n = read(source, b, sizeof b);
    if (n < 0) {
        finish_copy(n);
        return;
    }
    if ((!n && copied != amount) || (uint64_t)n > amount - copied) {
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
    if (k != COPYFILE)
        reload = 1;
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
        result(picker_open(dst, EDIT));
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
    // A previous failed cleanup must never prefix this copy.
    int r = call(SYS_SPOOL, 0, 0, 0, 0, 0);
    if (r < 0) {
        finish_copy(r);
        return;
    }
    busy = COPYING;
}
static void find_name(void) {
    if (!*entry || len(entry) > 56) {
        status("Нет совпадений");
        return;
    }
    scan_begin(FINDING);
}
static void file_event(Event e) {
    if (busy) {
        if ((e.t == KEY && e.a == 1) || (click(e) && e.b >= H - 30)) {
            if (busy == COPYING)
                finish_copy(-EINTR);
            else {
                scan_cancel();
                sel = clamp(sel, top, top + shown - 1);
            }
        } else if (busy == COPYING)
            copy_step();
        else if (!picking && busy == LISTING && e.t == KEY && (e.a == 61 || e.b == 6)) {
            scan_cancel();
            dialog(FINDTEXT, "Часть имени в этой папке", 0);
        } else
            scan_step();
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
    if (key == 62)
        reload = 1;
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
            else if (picking == '=') {
                copystr(pick_leaf, s + len(path), sizeof pick_leaf);
                pick_name = 1;
            } else {
                int mode = !picking && file_movie(s) ? PLAYER : picking == '^' ? VIEWER : picking == '~' || (!picking && file_html(s)) ? WEB : EDIT;
                int r = picker_open(s, mode);
                if (picking && r >= 0)
                    done = 1;
                else
                    result(r);
            }
        } else if (picking) {
            status("Проверьте выбор");
        }
    }
    if (key == 61 || (e.t == KEY && e.b == 6))
        dialog(FINDTEXT, "Часть имени в этой папке", 0);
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
