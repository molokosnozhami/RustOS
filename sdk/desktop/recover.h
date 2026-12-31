// A selection is bound to the generation actually displayed, not its index.
typedef struct {
    uint64_t key, bytes, pinned;
    char name[1032];
} Recovery;
static Recovery current;
static int picked, previewing, restore_edit;
static uint64_t part, next_part, back_pages[64];
static unsigned back_count;
static void recovery_action(int kind) {
    int r =
        kind == DROP ? gui(43, 1, 0, 0, current.key) : gui(42, 0, entry, len(entry), current.key);
    if (r < 0)
        result(r);
    else {
        picked = previewing = 0;
        status(kind == DROP ? "Точка удалена" : "Создана отдельная копия");
        if (kind == RESTORE && restore_edit && picker_open(entry, 0) < 0)
            status("Копия создана. Откройте через Ctrl+O");
    }
}
static void recovery_draw(void) {
    if (previewing) {
        char b[1025];
        for (int i = 0; i < 8; i++)
            b[i] = (char)(part >> (8 * i));
        int n = gui(41, 0, b, 1024, current.key);
        if (n < 0) {
            previewing = 0;
            result(n);
        } else {
            b[n] = 0;
            int x = 10, y = 30;
            const char *p = b;
            label(10, 6, current.name, W - 6, t.accent);
            while (p < b + n && y < H - 44) {
                if (p != b && b + n - p < 4 && part + n < current.bytes)
                    break;
                U ch = rune(&p);
                if (ch != 10)
                    glyph(x, y, ch < 32 ? ' ' : ch, t.text);
                if (ch == 10 || (x += CW) > W - 20) {
                    x = 10;
                    y += LH;
                }
            }
            next_part = part + (p - b);
            foot("PgUp/PgDn   Esc  Назад");
            return;
        }
    }
    int rows = max(1, (H - 90) / 51), first = picked / rows * rows;
    label(10, 8, "Точки восстановления   /   новые сверху", W - 4, t.accent);
    current.key = 0;
    for (int i = 0; i < rows; i++) {
        Recovery r;
        int code = gui(40, first + i, &r, sizeof r, 0);
        if (code < 0) {
            if (code != -ENOENT)
                result(code);
            else if (first + i == 0)
                txt(10, 40, "Нет черновиков", t.dim);
            break;
        }
        int y = 34 + i * 51;
        if (first + i == picked) {
            current = r;
            fill(5, y, W - 10, 47, t.sel);
        }
        label(12, y + 4, r.name, W - 10, t.text);
        int x = num(21, y + 25, r.key, t.accent);
        txt(12, y + 25, "#", t.dim);
        x = num(x + 16, y + 25, r.bytes, t.dim);
        label(x, y + 25, r.pinned ? " Б   с оригиналом" : " Б   полная копия", W - 5, t.dim);
    }
    if (!current.key && picked)
        picked = 0;
    if (current.key) {
        int w = (W - 12) / 3;
        button(4, H - 57, w, "Просмотр", 0);
        button(6 + w, H - 57, w, "Копия", 1);
        button(8 + 2 * w, H - 57, w, "Удалить", 0);
    }
    foot("C: копия   E: копия в редакторе   Esc");
}
static void recovery_event(Event e) {
    int k = e.t == KEY ? e.a : 0;
    if (previewing) {
        if (k == 1 || k == 28 || click(e))
            previewing = 0;
        if (k == 73 && part)
            part = back_count ? back_pages[--back_count] : 0;
        if (k == 81 && next_part > part && next_part < current.bytes) {
            if (back_count == 64) {
                for (int i = 1; i < 64; i++)
                    back_pages[i - 1] = back_pages[i];
                back_count--;
            }
            back_pages[back_count++] = part;
            part = next_part;
        }
        return;
    }
    if (k == 1) {
        done = 1;
        return;
    }
    if (click(e)) {
        int rows = max(1, (H - 90) / 51);
        if (e.b >= H - 57 && e.b < H - 32)
            k = e.a < W / 3 ? 28 : e.a < 2 * W / 3 ? 46 : 83;
        else if (e.b >= 34 && e.b < 34 + 51 * rows) {
            int i = picked / rows * rows + (e.b - 34) / 51;
            Recovery test;
            if (gui(40, i, &test, sizeof test, 0) == 0)
                picked = i;
        }
    }
    if (k == 72 && picked)
        picked--;
    if (!current.key)
        return;
    if (k == 80) {
        Recovery test;
        if (gui(40, picked + 1, &test, sizeof test, 0) == 0)
            picked++;
    }
    if (k == 28) {
        previewing = 1;
        part = back_count = 0;
    }
    if (k == 46 || k == 18) {
        restore_edit = k == 18;
        char b[24], name[64];
        join(name, sizeof name, "/restored-", dec(b + 24, current.key));
        dialog(RESTORE, restore_edit ? "Создать копию и открыть" : "Новый файл (полный путь)", name);
    }
    if (k == 83) {
        dialog(DROP, "Удалить точку восстановления?", 0);
        hot = 1;
    }
}
