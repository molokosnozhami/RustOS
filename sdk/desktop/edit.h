// Kernel owns the piece table and private spill file. Views are byte
// offsets. The working set in this process is independent of file size.
static int64_t cursor, anchor, length, view, cache = -1, after_page;
static int cached, modified;
static uint64_t first_edit, due, point;
static void checkpoint(void) {
    if (!due || (uint64_t)time_ms() < due)
        return;
    long id = gui(35, 0, 0, 0, 0);
    if (id < 0) {
        result(id);
        first_edit = time_ms();
        due = first_edit + 5000;
        return;
    }
    point = id;
    due = 0;
    status("Точка на диске. Оригинал не изменён");
}
static char page[8192], findstr[512];
static int64_t cells[56][128];
static int rows, cols;
static int edit_open(const char *p) {
    if (!*p) {
        char s[32];
        for (int i = 1; i < 100000; i++) {
            char b[22];
            join(s, 32, "/note-", dec(b + 22, i));
            int fd = open(s, O_CREATE | O_EXCL | O_WRITE);
            if (fd == -EEXIST)
                continue;
            if (fd < 0)
                return fd;
            close(fd);
            copystr(path, s, 512);
            break;
        }
    } else
        copystr(path, p, 512);
    length = gui(30, 0, path, len(path), 0);
    if (length < 0)
        return length;
    char name[96];
    join(name, 96, "Редактор   /   ", path + 1);
    title(name);
    return 0;
}
static int byteat(int64_t at) {
    if (at < 0 || at >= length)
        return -1;
    if (at < cache || cache < 0 || at >= cache + cached) {
        cache = at / 8192 * 8192;
        cached = gui(31, 0, page, sizeof page, cache);
        if (cached <= 0) {
            cache = -1;
            status("Ошибка чтения");
            return -1;
        }
    }
    if (at - cache >= cached)
        return -1;
    return (unsigned char)page[at - cache];
}
static int64_t prev(int64_t at) {
    if (at <= 0)
        return 0;
    int n = 0;
    while (--at > 0 && n++ < 3 && (byteat(at) & 192) == 128) {
    }
    return at;
}
static int64_t next(int64_t at) {
    if (at >= length)
        return length;
    int n = 0;
    while (++at < length && n++ < 3 && (byteat(at) & 192) == 128) {
    }
    return at;
}
static int64_t low(void) { return cursor < anchor ? cursor : anchor; }
static int64_t high(void) { return cursor > anchor ? cursor : anchor; }
static void change(const char *b, int n) {
    int64_t pos = low(), del = high() - pos;
    if (del > UINT32_MAX) {
        status("Слишком большой диапазон");
        return;
    }
    int64_t r = gui(32, del, b, n, pos);
    if (r < 0) {
        result(r);
        return;
    }
    cursor = anchor = pos + n;
    length = r;
    cache = -1;
    modified = 1;
    uint64_t now = time_ms();
    if (!due)
        first_edit = now;
    due = now + 5000;
    if (due > first_edit + 30000)
        due = first_edit + 30000;
    if (view > cursor)
        view = cursor;
}
static int save_doc(void) {
    int r = gui(33, 0, 0, 0, 0);
    if (r == -EREOPEN) {
        modified = 0;
        due = point = 0;
        status("Записано. Закройте и откройте файл");
        return 0;
    }
    if (r < 0) {
        result(r);
        return 0;
    }
    modified = 0;
    due = point = 0;
    status("Сохранено");
    return 1;
}
static void search(void) {
    if (!entry[0])
        return;
    copystr(findstr, entry, sizeof findstr);
    int n = len(findstr);
    for (int pass = 0; pass < 2; pass++) {
        int64_t stop = pass ? cursor : length;
        for (int64_t i = pass ? 0 : cursor; i < stop && i + n <= length; i++) {
            int j = 0;
            while (j < n && byteat(i + j) == (unsigned char)findstr[j])
                j++;
            if (j == n) {
                anchor = i;
                cursor = i + n;
                view = i;
                return;
            }
        }
    }
    status("Не найдено");
}
static int64_t line_before(int64_t at) {
    int i = 0;
    if (!at)
        return 0;
    at = prev(at);
    while (at > 0 && byteat(at - 1) != 10 && ++i < cols)
        at = prev(at);
    return at;
}
static int64_t line_after(int64_t at) {
    for (int i = 0; i < cols && at < length; i++) {
        int ch = byteat(at);
        at = next(at);
        if (ch == 10)
            break;
    }
    return at;
}
static void reveal(void) {
    if (cursor < view || cursor >= after_page) {
        view = cursor;
        for (int i = 0; i < cols && view > 0 && byteat(view - 1) != 10; i++)
            view = prev(view);
        for (int j = 1; j < rows / 2 && view; j++)
            view = line_before(view);
    }
}
static void edit_draw(void) {
    rows = clamp((H - 43) / LH, 1, 55);
    cols = clamp((W - 62) / CW, 1, 126);
    fill(0, 0, 40, H, t.term);
    fill(40, 0, 1, H, t.line);
    int64_t pos = view;
    int line_no = 1;
    for (int j = 0; j < rows; j++) {
        int y = 9 + j * LH;
        int present = pos <= length;
        int64_t start = pos;
        int x = 0;
        for (; x < cols && pos < length; x++) {
            cells[j][x] = pos;
            int c = byteat(pos);
            int l = 51 + x * CW;
            if (pos >= low() && pos < high())
                fill(l, y - 2, 8, 20, t.sel);
            if (pos == cursor && focused)
                fill(l - 1, y, 2, 16, t.accent);
            int64_t end = next(pos);
            if (c == 10) {
                pos = end;
                break;
            }
            char a[5] = {0};
            for (int i = 0; i < 4 && pos + i < end; i++)
                a[i] = byteat(pos + i);
            const char *s = a;
            if (c > 32)
                glyph(l, y, rune(&s), start == 0 && path[1] == 'g' ? t.accent : t.text);
            pos = end;
        }
        int64_t last = pos > start && byteat(pos - 1) == 10 ? pos - 1 : pos;
        for (int i = x; i <= cols; i++)
            cells[j][i] = last > length ? length : last;
        if (present) {
            if (!view)
                num(10, y, line_no,
                    focused && cursor >= start && cursor <= last ? t.accent : t.dim);
            else if (start == view || byteat(start - 1) == 10)
                txt(17, y, ":", t.dim);
            if (last == length) {
                if (cursor == length && focused)
                    fill(51 + x * 8, y, 2, 16, t.accent);
                pos++;
            }
            if (byteat(pos - 1) == 10)
                line_no++;
        }
    }
    after_page = pos;
    if (length > 0 && pos <= length + 1 && (view || pos < length))
        scroll(view * 10000 / length, max(1, (pos - view) * 10000 / length), 10000, 4, H - 36);
    foot(!modified ? "Ctrl+O Открыть   Ctrl+S Запись   Ctrl+F Поиск"
         : due     ? (point ? "Есть правки после точки" : "Нет точки восстановления")
                   : "Точка на диске   Ctrl+S сохранить");
    if (!*message && W > 485) {
        int k = num(W - 100, H - 22, length, t.dim);
        txt(k, H - 22, " B", t.dim);
    }
    if (modified)
        txt(W - 24, H - 22, "*", t.accent);
}
static void edit_event(Event e) {
    if (e.t == BUTTON && e.d) {
        for (int i = 0; i < 3; i++)
            view = e.d > 0 ? line_after(view) : line_before(view);
        return;
    }
    if ((click(e) || (e.t == MOVE && (e.c & 1))) && rows) {
        cursor = cells[clamp((e.b - 7) / LH, 0, rows - 1)][clamp((e.a - 47) / 8, 0, cols)];
        if (click(e) && !(e.f & SHIFT))
            anchor = cursor;
        return;
    }
    if (e.t != KEY)
        return;
    char b[4096];
    int code = e.a;
    if (e.b == 19) {
        save_doc();
        return;
    }
    if (e.b == 6) {
        dialog(FINDTEXT, "Найти", findstr);
        return;
    }
    if (e.b == 1) {
        anchor = 0;
        cursor = length;
    } else if (e.b == 3 || e.b == 24) {
        if (high() == low())
            return;
        if (high() - low() > 4096) {
            status("Буфер обмена: 4096 байт");
            return;
        }
        int r = gui(31, 0, b, high() - low(), low());
        if (r < 0) {
            result(r);
            return;
        }
        r = gui(23, 0, b, r, 0);
        if (r < 0) {
            result(r);
            return;
        }
        if (e.b == 24)
            change(0, 0);
        else
            status("Скопировано");
    } else if (e.b == 22) {
        int r = gui(24, 0, b, sizeof b, 0);
        if (r > 0)
            change(b, r);
    } else if (e.b == 8 || code == 83) {
        if (anchor == cursor)
            anchor = e.b == 8 ? prev(cursor) : next(cursor);
        if (anchor != cursor)
            change(0, 0);
    } else if (e.b >= 32 || e.b == 10 || e.b == 9)
        change(b, encode(e.b, b));
    else {
        if (code == 75)
            cursor = prev(cursor);
        if (code == 77)
            cursor = next(cursor);
        if (code == 71) {
            if (e.c & CTRL)
                cursor = 0;
            else
                while (cursor && byteat(cursor - 1) != 10)
                    cursor = prev(cursor);
        }
        if (code == 79) {
            if (e.c & CTRL)
                cursor = length;
            else
                while (cursor < length && byteat(cursor) != 10)
                    cursor = next(cursor);
        }
        if (code == 72 || code == 80) {
            int64_t s = cursor;
            int x = 0;
            while (s > 0 && byteat(s - 1) != 10 && x < cols) {
                s = prev(s);
                x++;
            }
            cursor = code == 72 ? line_before(s) : line_after(s);
            while (x-- > 0 && cursor < length && byteat(cursor) != 10)
                cursor = next(cursor);
        }
        if (code == 73 || code == 81)
            for (int j = 1; j < rows; j++)
                cursor = code == 73 ? line_before(cursor) : line_after(cursor);
        if (!(e.c & SHIFT))
            anchor = cursor;
    }
    reveal();
}
