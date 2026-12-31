// No directory, raw input, clipboard, child process or network capability.
// Page offsets refer to a single read-only descriptor, not to the pathname.
static int view_fd = -1;
static int64_t view_at, view_next, view_size, view_back[64];
static int view_depth;
static int viewer_open(const char *name) {
    if (!*name)
        return 0;
    view_fd = open(name, O_READ);
    if (view_fd < 0)
        return view_fd;
    view_size = seek(view_fd, 0, 2);
    if (view_size < 0)
        return view_size;
    copystr(path, name, sizeof path);
    return 0;
}
static void viewer_draw(void) {
    if (view_fd < 0) {
        label(12, 12, "Доступ к файлу не выдан", W - 8, t.text);
        label(12, 36, "Ctrl+O  Читать", W - 8, t.accent);
        label(12, 58, "Ctrl+E  Редактировать", W - 8, t.accent);
        foot("Alt+R  Восстановить черновик");
        return;
    }
    label(10, 6, path, W - 8, t.accent);
    char bytes[4097];
    int n = seek(view_fd, view_at, 0) < 0 ? -EIO : read(view_fd, bytes, 4096);
    if (n < 0) {
        result(n);
        foot("");
        return;
    }
    bytes[n] = 0;
    int x = 10, y = 30;
    const char *p = bytes;
    while (p < bytes + n && y + 16 <= H - 30) {
        if (bytes + n - p < 4 && view_at + n < view_size)
            break;
        U c = rune(&p);
        if (c != 10)
            glyph(x, y, c < 32 ? ' ' : c, t.text);
        if (c == 10 || (x += CW) > W - 17) {
            x = 10;
            y += LH;
        }
    }
    view_next = view_at + (p - bytes);
    foot("Ctrl+O Читать   PgUp/Dn   Home");
}
static void viewer_event(Event e) {
    if (e.t != KEY || view_fd < 0)
        return;
    if (e.a == 71) {
        view_depth = 0;
        view_at = 0;
    } else if (e.a == 73)
        view_at = view_depth ? view_back[--view_depth] : 0;
    else if (e.a == 81 && view_next > view_at && view_next < view_size) {
        if (view_depth == 64) {
            for (int i = 1; i < 64; i++)
                view_back[i - 1] = view_back[i];
            view_depth--;
        }
        view_back[view_depth++] = view_at;
        view_at = view_next;
    } else if (e.b == 19 || e.b >= 32)
        status("Только чтение");
}
