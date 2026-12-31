// Terminal emulator for the same /bin/sh image as the console.
enum { HISTORY = 256, COLUMNS = 128 };
typedef struct {
    U text[HISTORY][COLUMNS], rune;
    int x, y, rows, cols, base, used, scroll, lead, esc, arg[3], index, fg, bg, inverse, hide;
} Term;
static U *row(Term *p, int y) { return p->text[(p->base + y + HISTORY) % HISTORY]; }
static void erase(Term *p, int y, int x) {
    for (; x < COLUMNS; x++)
        row(p, y)[x] = 0;
}
static void down(Term *p) {
    p->x = 0;
    if (p->y + 1 == p->rows) {
        p->base = (p->base + 1) % HISTORY;
        erase(p, p->y, 0);
        p->used = min(p->used + 1, HISTORY - p->rows);
    } else
        p->y++;
}
static void geometry(Term *p, int w, int h, int id) {
    int r = clamp((h - 14) / 16, 1, 100), c = clamp((w - 20) / 8, 1, COLUMNS);
    if (r == p->rows && c == p->cols)
        return;
    if (p->y >= r) {
        int d = p->y - r + 1;
        p->base = (p->base + d) % HISTORY;
        p->used += d;
        p->y -= d;
    }
    for (int j = p->rows; j < r; j++)
        erase(p, j, 0);
    p->used = min(p->used, HISTORY - r);
    p->scroll = 0;
    p->rows = r;
    p->cols = c;
    gui(11, id, 0, 0, (r << 16) | c);
}
static void ansi(Term *p, int b) {
    int n = p->arg[0], k = max(1, n);
    switch (b) {
    case 'A':
        p->y = max(0, p->y - k);
        break;
    case 'B':
        p->y = min(p->rows - 1, p->y + k);
        break;
    case 'C':
        p->x = min(p->cols - 1, p->x + k);
        break;
    case 'D':
        p->x = max(0, p->x - k);
        break;
    case 'H':
    case 'f':
        p->y = min(p->rows, k) - 1;
        p->x = clamp(p->arg[1] - 1, 0, p->cols - 1);
        break;
    case 'J':
        if (n == 2)
            p->x = p->y = 0;
        for (int y = p->y; y < p->rows; y++)
            erase(p, y, y == p->y ? p->x : 0);
        break;
    case 'K':
        erase(p, p->y, n == 2 ? 0 : p->x);
        break;
    case 'm':
        for (int i = 0; i <= p->index; i++) {
            int a = p->arg[i];
            if (!a)
                p->fg = p->bg = p->inverse = 0;
            if (a == 7)
                p->inverse = 1;
            if (a >= 30 && a <= 37)
                p->fg = a - 29;
            if (a >= 90 && a <= 97)
                p->fg = a - 89;
            if (a >= 40 && a <= 47)
                p->bg = a - 39;
        }
        break;
    case 'h':
    case 'l':
        if (n == 25)
            p->hide = b == 'l';
        break;
    }
}
static void feed(Term *p, unsigned b) {
    if (!p->rows)
        return;
    if (b == 27) {
        p->lead = 0;
        p->esc = 1;
        return;
    }
    if (p->esc == 1) {
        p->esc = b == '[' ? 2 : 0;
        p->arg[0] = p->arg[1] = p->arg[2] = p->index = 0;
        return;
    }
    if (p->esc) {
        int *v = &p->arg[p->index];
        if (b >= '0' && b <= '9')
            *v = min(999, *v * 10 + b - '0');
        else if (b == ';')
            p->index = min(p->index + 1, 2);
        else if (b != '?') {
            ansi(p, b);
            p->esc = 0;
        }
        return;
    }
    if (b < 128)
        p->lead = 0;
    if (b == '\n') {
        down(p);
        return;
    }
    if (b == '\r') {
        p->x = 0;
        return;
    }
    if (b == 8) {
        p->x = max(0, p->x - 1);
        return;
    }
    if (b == 9) {
        p->x = min(p->cols, (p->x + 8) & ~7);
        return;
    }
    if (b < 32)
        return;
    if (b >= 192) {
        p->lead = b < 224 ? 1 : b < 240 ? 2 : 3;
        p->rune = b & (127 >> (p->lead + 1));
        return;
    }
    if (p->lead) {
        p->rune = p->rune * 64 + (b & 63);
        if (--p->lead)
            return;
        b = p->rune;
    }
    if (p->x >= p->cols)
        down(p);
    row(p, p->y)[p->x++] = b | (p->fg << 21) | (p->bg << 25) | (p->inverse << 29);
}
static void terminal(Term *p, int x, int y, int w, int h, int focus, int single) {
    static const U colors[] = {0,        0x263346, 0xff796d, 0x60dbad, 0xffc77d,
                               0x86b9ff, 0xd7a4fe, 0x6edbdc, 0xe6edf7};
    if (single)
        fill(x, y + 7 + 16 * p->y, w, 16, t.term);
    else
        fill(x, y, w, h, t.term);
    for (int j = single ? p->y : 0; j < (single ? p->y + 1 : p->rows); j++) {
        U *a = row(p, j - p->scroll);
        for (int i = 0; i < p->cols; i++) {
            U v = a[i], f = colors[(v >> 21) & 15], bg = colors[(v >> 25) & 15];
            if (!f)
                f = t.text;
            if (v >> 29) {
                bg = t.accent;
                f = t.ink;
            }
            int l = x + 10 + i * 8, r = y + 7 + j * 16;
            if (bg)
                fill(l, r, 8, 16, bg);
            if (v)
                glyph(l, r, v & 0x1fffff, f);
        }
    }
    if (!p->hide && !p->scroll && focus)
        fill(x + 10 + min(p->cols - 1, p->x) * 8, y + 7 + 16 * p->y, 7, 15, t.accent);
    if (p->scroll)
        txt(x + w - 70, y + 6, "SCROLL", t.accent);
}
static int termkey(Term *p, int id, Event e) {
    int code = e.a, mod = e.c, ch = e.b;
    if ((mod & SHIFT) && (code == 73 || code == 81)) {
        p->scroll = clamp(p->scroll + (code == 73 ? p->rows : -p->rows), 0, p->used);
        return 1;
    }
    char b[4096];
    int n = 0;
    if ((mod & CTRL) && (mod & SHIFT) && code == 46) {
        for (int j = 0; j < p->rows && n < 4000; j++) {
            U *a = row(p, j - p->scroll);
            int k = p->cols;
            while (k > 0 && !(a[k - 1] & 0x1fffff))
                k--;
            for (int i = 0; i < k && n < 4090; i++) {
                U c = a[i] & 0x1fffff;
                n += encode(c ? c : 32, b + n);
            }
            if (k && n < 4095)
                b[n++] = '\n';
        }
        gui(16, 0, b, n, 0);
        return 0;
    }
    if ((mod & CTRL) && (mod & SHIFT) && code == 47)
        n = gui(17, 0, b, sizeof b, 1);
    else if (ch)
        n = encode(ch, b);
    else {
        const char *seq = code == 72   ? "\033[A"
                          : code == 80 ? "\033[B"
                          : code == 75 ? "\033[D"
                          : code == 77 ? "\033[C"
                          : code == 71 ? "\033[H"
                          : code == 79 ? "\033[F"
                          : code == 83 ? "\033[3~"
                          : code == 73 ? "\033[5~"
                          : code == 81 ? "\033[6~"
                                       : "";
        copystr(b, seq, 32);
        n = len(b);
    }
    int redraw = p->scroll != 0;
    p->scroll = 0;
    if (n > 0 && gui(10, id, b, n, 0) < 0)
        print("GUI: terminal input queue full\n");
    return redraw;
}
