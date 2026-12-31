#include "gui.h"
#include "network.h"
#include "term.h"
typedef struct Frame Frame;
struct Frame {
    Frame *next;
    Frame *picker_owner;
    int picker;
    uint32_t pick_generation;
    int id, type, x, y, w, h, hidden, opened, redraw, cols, rows, tab, tabw, notified;
    int outline, restore, desk, visibility;
    char title[96];
    Term *term;
};
static Frame *frames, *focus, *zoom, *drag, *free_small, *free_term;
static Frame *closing, *capture;
static int split = 38, ratio = 55, ru, light, speed = 2, menu = -1, exiting, full = 1, panel = 1,
           orientation;
static int mx, my, buttons, dragbar, packets, scanmod, ext, dirty, cursor, visible, mode;
typedef struct Workspace Workspace;
struct Workspace {
    Workspace *next;
    Frame *selected;
    int id, split_pct, ratio_pct, horizontal, maximized;
};
static Workspace initial = {.split_pct = 38, .ratio_pct = 55};
static Workspace *spaces = &initial, *unused;
static int desk, ignore_buttons;
static unsigned char held[256];
static Frame *restored;
static int restoring;

static Frame *local(Frame *a) {
    while (a && a->desk != desk)
        a = a->next;
    return a;
}
static Frame *first_visible(void) {
    for (Frame *a = local(frames); a; a = local(a->next))
        if (!a->hidden)
            return a;
    return 0;
}
static unsigned mouse_swaps;
static int native_w, native_h;
static int64_t nettime, clockmin, lastmouse;
static uint64_t frames_sent, pixels;
static NetInfo net;
static Event damage[24];
static char notice[96];
static int64_t until;
static void warn(const char *s) {
    copystr(notice, s, 96);
    until = time_ms() + 2500;
    panel = 1;
    print("GUI: ");
    print(s);
    print("\n");
}
static void mark(int x, int y, int w, int h) {
    if (x >= W || y >= H || w <= 0 || h <= 0)
        return;
    if (x < 0) {
        w += x;
        x = 0;
    }
    if (y < 0) {
        h += y;
        y = 0;
    }
    if (w <= 0 || h <= 0)
        return;
    for (int i = 0; i < dirty; i++) {
        Event r = damage[i];
        if (x >= r.t && y >= r.a && x + w <= r.t + r.b && y + h <= r.a + r.c)
            return;
    }
    if (dirty == 24) {
        dirty = 1;
        damage[0] = (Event){0, 0, W, H, 0, 0, 0, 0};
        return;
    }
    damage[dirty++] = (Event){x, y, min(w, W - x), min(h, H - y), 0, 0, 0, 0};
}
static int send(Frame *a, Event e) {
    if (!a || !a->opened || a->term)
        return 0;
    int r = gui(6, a->id, &e, 0, 0);
    if (r == -EAGAIN)
        warn("Очередь окна заполнена");
    return r;
}
static void event(Frame *a, int type, int data) { send(a, (Event){type, data, 0, 0, 0, 0, 0, 0}); }
static void cancel_pointer(void) {
    if (capture)
        send(capture, (Event){BUTTON, mx - capture->x - 1, my - capture->y - BAR,
                              0, 0, buttons, scanmod, 0});
    if (buttons && (capture || drag || dragbar))
        ignore_buttons = 1;
    capture = drag = 0;
    dragbar = 0;
}
static void select_frame(Frame *a) {
    if (a == focus && a && !a->hidden)
        return;
    if (!focus || !a || focus->hidden || a->hidden || !a->w || zoom)
        full = 1;
    else {
        focus->outline = a->outline = 1;
        panel = 1;
    }
    if (focus != a) {
        cancel_pointer();
        // Revoke clipboard/focus before notifying the outgoing client.
        gui(12, 0, 0, 0, 0);
        event(focus, FOCUS, 0);
        for (int i = 0; i < 256; i++)
            if (held[i])
                held[i] = 2; // swallow repeats and release across the focus boundary
        focus = a;
        if (zoom)
            zoom = a;
        gui(12, a ? a->id : 0, 0, 0, 0);
        event(a, FOCUS, 1);
    }
    if (a) {
        a->restore |= a->hidden;
        a->hidden = 0;
    }
}
#include "desks.h"
static void minimize(Frame *a) {
    if (!a)
        return;
    a->hidden = 1;
    zoom = 0;
    select_frame(first_visible());
}
static void swap(Frame *a, Frame *b) {
    if (!a || !b || a == b)
        return;
    // Swap list positions, never the objects referenced by focus or capture.
    Frame **l = &frames, **r = &frames;
    while (*l != a)
        l = &(*l)->next;
    while (*r != b)
        r = &(*r)->next;
    Frame *n = a->next, *m = b->next;
    if (n == b) {
        *l = b;
        b->next = a;
        a->next = m;
    } else if (m == a) {
        *r = a;
        a->next = b;
        b->next = n;
    } else {
        *l = b;
        *r = a;
        a->next = m;
        b->next = n;
    }
    full = 1;
}
static void memory(const char *name) {
    uint64_t m[16];
    info(0, 0, m);
    print("desktop ");
    print(name);
    print(" KiB=");
    number(m[0] - m[1]);
    print(" free=");
    number(m[1]);
    print(" peak_KiB=");
    number(gui(15, 0, 0, 0, 0));
    print(" ticks=");
    number(m[8]);
    print(" idle=");
    number(m[10]);
    print(" frames=");
    number(frames_sent);
    print(" pixels=");
    number(pixels);
    print(" pointer=");
    number(mx);
    print(",");
    number(my);
    print(" swaps=");
    number(mouse_swaps);
    print("\n");
}
static int launch(int type, const char *path) {
    // Alt+E creates an empty note here, not in an unrestricted editor.
    char note[32] = "/note-";
    if (type == EDIT && (!path || !*path)) {
        int fd = -EEXIST;
        for (int i = 1; i < 100000 && fd == -EEXIST; i++) {
            char digits[22];
            copystr(note + 6, dec(digits + 22, i), sizeof note - 6);
            fd = open(note, O_CREATE | O_EXCL | O_WRITE);
        }
        if (fd < 0) {
            warn("Не удалось создать заметку");
            return 0;
        }
        close(fd);
        path = note;
    }
    Frame **pool = type == TERM ? &free_term : &free_small;
    Frame *a = *pool;
    if (a)
        *pool = a->next;
    else {
        long mem = pages((sizeof *a + (type == TERM ? sizeof(Term) : 0) + 4095) / 4096);
        if (mem < 0) {
            warn("Недостаточно памяти");
            return 0;
        }
        a = (Frame *)mem;
    }
    *a = (Frame){.desk = desk, .type = type, .redraw = 1};
    copystr(a->title, names[type], 96);
    int id;
    if (type == TERM) {
        a->term = (Term *)(a + 1);
        *a->term = (Term){0};
        id = gui(8, 0, 0, 0, 0);
        a->opened = 1;
    } else if (type == PLAYER) {
        char args[550] = "/bin/play\0-window";
        copystr(args + 18, path, 512);
        id = spawn_limited(args, 19 + len(path), CAP_FILE | CAP_NOEXEC | CAP_PCM, path);
    } else if (type == DEMO) {
        const char *prog = path ? path : "/bin/pixels";
        id = spawn(prog, len(prog) + 1);
    } else {
        char args[560] = "/bin/tiles";
        args[11] = '0' + type;
        copystr(args + 13, path ? path : "", 512);
        if (type == EDIT && args[13])
            id = spawn_limited(args, 14 + len(args + 13),
                               CAP_FILE | CAP_REPLACE | CAP_CLIP | CAP_NOEXEC, args + 13);
        else if (type == VIEWER)
            id = spawn_limited(args, 14 + len(args + 13),
                               CAP_NOEXEC | (args[13] ? CAP_FILE : 0), args[13] ? args + 13 : 0);
        else if (type == WEB)
            id = spawn_limited(args, 14 + len(args + 13),
                               CAP_BROWSER | CAP_CLIP | (args[13] ? CAP_FILE : 0), args[13] ? args + 13 : 0);
        else if (type == TASKS)
            id = spawn_limited(args, 14, CAP_TASK | CAP_NOEXEC, 0);
        else
            id = spawn(args, 14 + len(args + 13));
    }
    if (id < 0) {
        a->next = *pool;
        *pool = a;
        warn("Не удалось открыть окно");
        return 0;
    }
    if (type == FILES && path && (path[0] == '?' || path[0] == '^' || path[0] == '=' || path[0] == '$' || path[0] == '~')) {
        a->picker = path[0];
        a->picker_owner = focus;
    }
    a->id = id;
    Frame **p = &frames;
    while (*p)
        p = &(*p)->next;
    *p = a;
    if (restoring)
        restored = a; // Do not temporarily grant background clients the clipboard.
    else
        select_frame(a);
    return 1;
}
static void close_frame(Frame *a, int force) {
    if (!a)
        return;
    if (a->term || force || !a->opened) {
        gui(7, a->id, 0, 0, 0);
    } else
        event(a, CLOSE, 0);
}
static void reaped(Frame **link, int status) {
    Frame *a = *link;
    if (status && (a->type == VIEWER || a->type == EDIT))
        warn("Не удалось открыть документ");
    print("window exit ");
    number(a->id);
    print(" code=");
    number(status);
    print("\n");
    *link = a->next;
    for (Frame *f = frames; f; f = f->next)
        if (f->picker_owner == a) {
            f->picker_owner = 0;
            // A forced browser exit bypasses its own GUI 62 cleanup.
            if (f->picker == '$')
                close_frame(f, 1);
        }
    Workspace *w = workspace(a->desk, 0);
    if (w->selected == a) {
        w->selected = 0;
        w->maximized = 0;
    }
    if (closing == a)
        closing = 0;
    if (a == drag)
        drag = 0;
    if (a == capture) {
        capture = 0;
        ignore_buttons = buttons != 0;
    }
    if (a->picker == '$' && a->picker_owner && a->picker_owner->type == WEB)
        event(a->picker_owner, DOWNLOAD_PICKED, a->pick_generation);
    if (a == zoom)
        zoom = 0;
    if (a == focus) {
        gui(12, 0, 0, 0, 0);
        focus = 0;
        Frame *owner = a->picker_owner;
        select_frame(owner && owner->desk == desk ? owner : first_visible());
    }
    Frame **pool = a->term ? &free_term : &free_small;
    a->next = *pool;
    *pool = a;
    // The page API can only trim the heap tail. Reuse middle holes by
    // class, and drain all trailing holes when the high frame is closed.
    for (;;) {
        uintptr_t end = pages(0);
        int trimmed = 0;
        for (int i = 0; i < 2 && !trimmed; i++) {
            Frame **p = i ? &free_term : &free_small;
            int blocks = (sizeof(Frame) + (i ? sizeof(Term) : 0) + 4095) / 4096;
            while (*p) {
                if ((uintptr_t)*p + 4096 * blocks == end) {
                    *p = (*p)->next;
                    pages(-blocks);
                    trimmed = 1;
                    break;
                }
                p = &(*p)->next;
            }
        }
        if (!trimmed)
            break;
    }
    if (status == 12)
        warn("Недостаточно памяти для окна");
    else if (status == 16)
        warn("Документ уже открыт");
    else if (status != 0 && status != 137)
        warn("Приложение завершилось с ошибкой");
    full = 1;
}
static int shown(Frame *a) { return a->desk == desk && !a->hidden && (!zoom || a == zoom); }
static void layout(void) {
    int n = 0;
    for (Frame *a = frames; a; a = a->next)
        n += shown(a);
    int u = orientation ? H - PANEL : W, v = orientation ? W : H - PANEL;
    int limit = 1 + (v - GAP) / (orientation ? 246 : 171);
    while (n > limit) {
        Frame *last = 0;
        for (Frame *a = frames; a; a = a->next)
            if (shown(a) && a != focus)
                last = a;
        if (!last)
            break;
        last->hidden = 1;
        n--;
    }
    visible = n;
    int i = 0, cut = clamp(u * split / 100, orientation ? 175 : 252, u - (orientation ? 175 : 252));
    for (Frame *a = frames; a; a = a->next)
        if (shown(a)) {
            int x = GAP, y = GAP, w = u - 2 * GAP, h = v - 2 * GAP;
            if (n > 1) {
                if (!i)
                    w = cut - GAP - GAP / 2;
                else {
                    x = cut + GAP / 2;
                    w = u - x - GAP;
                    int start = (v - GAP) * (i - 1) / (n - 1), end = (v - GAP) * i / (n - 1);
                    if (n == 3) {
                        int size = orientation ? 246 : 166;
                        int split_at = clamp((v - GAP) * ratio / 100, size, v - GAP - size);
                        if (i == 1)
                            end = split_at;
                        else
                            start = split_at;
                    }
                    y = start + GAP;
                    h = end - y;
                }
            }
            a->x = orientation ? y : x;
            a->y = orientation ? x : y;
            a->w = orientation ? h : w;
            a->h = orientation ? w : h;
            if (zoom == a && a->type == PLAYER) {
                // In fullscreen even the dock belongs to the video. Keep the
                // same content-origin arithmetic in copy and mouse paths.
                a->x = -1;
                a->y = -BAR;
                a->w = W + 2;
                a->h = H + BAR + 1;
            }
            int cw = a->w - 2, ch = a->h - BAR - 1;
            if (a->term)
                geometry(a->term, cw, ch, a->id);
            if (a->opened && (a->cols != cw || a->rows != ch || a->notified != light + 1)) {
                if (!send(a, (Event){SIZE, cw, ch, light, ru, speed, mode, (native_w << 16) | W})) {
                    a->cols = cw;
                    a->rows = ch;
                    a->notified = light + 1;
                    a->restore = 0;
                }
            } else if (a->restore && a->opened) {
                event(a, PAINT, 0);
                a->restore = 0;
            }
            i++;
        }
}
static void decor(Frame *a, int outline) {
    if (zoom == a && a->type == PLAYER) {
        a->outline = 0;
        a->redraw = 1;
        return;
    }
    int x = a->x, y = a->y, w = a->w, r = x + w;
    int hot = focus == a;
    U c = hot ? t.accent : t.dim;
    if (!outline)
        fill(x, y, w, a->h, t.bg);
    border(x, y, w, a->h, hot ? t.accent : t.line);
    fill(x + 1, y + 1, w - 2, BAR - 1, hot ? t.sel : t.bar);
    if (hot)
        fill(x + 1, y + 8, 3, 18, c);
    icon(x + 13, y + 9, a->type, c);
    label(x + 38, y + 9, a->title, r - 83, hot ? t.text : t.dim);
    fill(r - 72, y + 21, 10, 1, c);
    border(r - 49, y + 12, 10, 10, c);
    if (zoom)
        border(r - 46, y + 10, 9, 9, c);
    line(r - 24, y + 12, r - 15, y + 21, c);
    line(r - 24, y + 21, r - 15, y + 12, c);
    a->outline = 0;
    if (outline) {
        mark(x, y, w, BAR);
        mark(x, y + BAR, 1, a->h - BAR);
        mark(r - 1, y + BAR, 1, a->h - BAR);
        mark(x, y + a->h - 1, w, 1);
    }
    if (!outline || a->term)
        a->redraw = 1;
}
static void dock(void) {
    int y = H - PANEL;
    fill(0, y, W, PANEL, t.panel);
    fill(0, y, W, 1, t.line);
    icon(14, y + 13, DEMO, t.accent);
    txt(38, y + 12, "RustOS", t.text);
    line(94, y + 19, 98, y + 15, t.dim);
    line(98, y + 15, 102, y + 19, t.dim);
    fill(116, y + 9, 1, 22, t.line);
    int n = 0, selected = 0, hidden = 0;
    for (Frame *a = local(frames); a; a = local(a->next)) {
        if (a == focus)
            selected = n;
        n++;
        hidden += a->hidden;
    }
    // A bordered, numbered switcher, not a row of color-only indicators.
    int left = W - 282;
    border(left, y + 6, 96, 29, t.dim);
    txt(left + 3, y + 12, "<", t.text);
    num(left + 12, y + 12, desk + 1, t.text);
    txt(left + 85, y + 12, ">", t.text);
    txt(left - 51, y + 12, "_", t.dim);
    num(left - 40, y + 12, hidden, t.text);
    // Keep an entire page of clickable tabs around the selected window.
    int available = W - 466, capacity = max(1, available / 30);
    int w = min(142, available / clamp(n, 1, capacity)), x = 126;
    int first = selected / capacity * capacity, i = 0;
    for (Frame *a = local(frames); a; a = local(a->next), i++) {
        a->tabw = 0;
        if (i < first || i >= first + capacity)
            continue;
        a->tab = x;
        a->tabw = w;
        if (w >= 26) {
            int hot = a == focus;
            if (hot) {
                fill(x, y + 5, w - 4, 31, t.sel);
                fill(x, y + 1, w - 4, 2, t.accent);
            }
            icon(x + 8, y + 12, a->type, hot ? t.accent : t.dim);
            if (a->hidden)
                fill(x + 8, y + 32, 14, 2, t.text);
            if (w > 52)
                label(x + 31, y + 12, names[a->type], x + w - 7, hot ? t.text : t.dim);
        }
        x += w;
    }
    if (until > time_ms()) {
        fill(118, y + 1, W - 456, 39, t.panel);
        label(133, y + 12, notice, W - 340, t.warn);
    }
    fill(W - 182, y + 9, 1, 22, t.line);
    txt(W - 165, y + 12, ru ? "RU" : "EN", t.text);
    for (int i = 0; i < 3; i++)
        fill(W - 133 + 5 * i, y + 24 - 4 * i, 3, 4 + 4 * i, net.address ? t.accent : t.dim);
    txt(W - 111, y + 12, net.address ? "LAN" : "---", t.dim);
    char tm[6] = {'0' + clockmin / 600,     '0' + clockmin / 60 % 10, ':',
                  '0' + clockmin % 60 / 10, '0' + clockmin % 10,      0};
    txt(W - 64, y + 12, tm, t.text);
    mark(0, y, W, PANEL);
}
static const char *const shortcuts[] = {"F", "E", "T", "P", "S", "W", "D", "X"};
static int menu_y(void) { return H - PANEL - 8 - 8 * 32 - 16; }
static void launcher(void) {
    int y = menu_y();
    fill(8, y, 248, 272, t.panel);
    border(8, y, 248, 272, t.line);
    for (int i = 0; i < 8; i++) {
        int l = y + 8 + 32 * i;
        U c = menu == i ? t.accent : t.text;
        if (i == menu)
            fill(13, l, 238, 32, t.sel);
        if (i == 7)
            fill(14, l, 236, 1, t.line);
        icon(25, l + 8, i, i == 7 ? t.warn : c);
        txt(54, l + 8, i == 7 ? "В консоль" : names[i], c);
        txt(190, l + 8, "Alt+", t.dim);
        txt(222, l + 8, shortcuts[i], c);
    }
    mark(8, y, 248, 272);
}
static void flush(void) {
    if (!dirty && !cursor)
        return;
    if (menu >= 0)
        launcher();
    U saved[20][14];
    for (int y = 0; y < 20 && my + y < H; y++)
        for (int x = 0; x < 14 && mx + x < W; x++)
            saved[y][x] = canvas[(my + y) * W + mx + x];
    for (int y = 0; y < 16; y++)
        for (int x = 0; x <= y * 3 / 4; x++)
            dot(mx + x, my + y, x == 0 || x == y * 3 / 4 || y == 15 ? 0x0b121b : 0xf6fafc);
    line(mx + 5, my + 12, mx + 9, my + 19, 0xf6fafc);
    line(mx + 6, my + 12, mx + 10, my + 19, 0xf6fafc);
    mark(mx, my, 14, 20);
    for (int i = 0; i < dirty; i++) {
        Event *r = damage + i;
        gui(2, 0, r, (uintptr_t)canvas, 0);
        pixels += r->b * r->c;
    }
    for (int y = 0; y < 20 && my + y < H; y++)
        for (int x = 0; x < 14 && mx + x < W; x++)
            canvas[(my + y) * W + mx + x] = saved[y][x];
    dirty = cursor = 0;
    frames_sent++;
}

#include "prefs.h"
static void preferences(void) {
    int small = 0;
    readprefs(&light, &ru, &speed, &small);
    if (native_w == 800)
        small = 0;
    if ((small ? 800 : native_w) != W) {
        if (gui(18, 0, 0, 0, small) < 0)
            warn("Режим недоступен");
        else {
            W = small ? 800 : native_w;
            H = small ? 600 : native_h;
            mx = W / 2;
            my = H / 2;
            dirty = 0;
            drag = 0;
            dragbar = 0;
        }
    }
    theme(light);
}
static void toggle(Frame *a) {
    select_frame(a);
    zoom = zoom ? 0 : a;
    full = 1;
}
static void action(int n) {
    menu = -1;
    full = 1;
    if (n == 7) {
        exiting = 1;
    } else
        launch(n, 0);
}
static U translate(int k) {
    static const char normal[] =
        "\0\0331234567890-=\b\tqwertyuiop[]\n\0asdfghjkl;'\x60\0\\zxcvbnm,./\0*\0 ";
    static const char shifted[] =
        "\0\033!@#$%^&*()_+\b\tQWERTYUIOP{}\n\0ASDFGHJKL:\"\x7e\0|ZXCVBNM<>?\0*\0 ";
    if (k > 57)
        return 0;
    int c = normal[k];
    if (scanmod & CTRL)
        return c >= 'a' && c <= 'z' ? c - 96 : c;
    if (ru) {
        const char *s = k >= 16 && k <= 27   ? "йцукенгшщзхъ"
                        : k >= 30 && k <= 40 ? "фывапролджэ"
                        : k >= 44 && k <= 52 ? "ячсмитьбю"
                        : k == 41            ? "ё"
                                             : 0;
        if (s) {
            s += 2 * (k >= 44 ? k - 44 : k == 41 ? 0 : k >= 30 ? k - 30 : k - 16);
            U ch = rune(&s);
            return !(scanmod & SHIFT) ? ch : ch == 0x451 ? 0x401 : ch - 32;
        }
    }
    return scanmod & SHIFT ? shifted[k] : c;
}
static void bench(void) {
    Event r = {0, 0, W, H, 0, 0, 0, 0};
    for (int round = 0; round < 2; round++) {
        int n = round ? 1024 : 32;
        int64_t start = time_ms();
        for (int i = 0; i < n; i++)
            gui(2, 0, &r, (uintptr_t)canvas, 0);
        int64_t elapsed = time_ms() - start;
        print("present ");
        number(n);
        print(" x ");
        number(r.b * r.c);
        print(" pixels, ms=");
        number(elapsed);
        print("\n");
        r.b = 128;
        r.c = 64;
    }
    full = 1;
}
#include "install.h"
#include "workspace.h"
static void key(int k, int ch, int up) {
    if (wizard) {
        if (!up) install_key(k, ch);
        return;
    }
    if (!up && k == 23 && (scanmod & ALT)) {
        menu = -1;
        request_install("");
        return;
    }
    if (!up && k == 68) {
        bench();
        return;
    }
    if (!up && exiting && k == 1) {
        exiting = 0;
    }
    if (!up && k == 60) {
        ru = !ru;
        panel = 1;
        return;
    }
    if (!up && k == 88) {
        memory("sample");
        return;
    }
    if (!up && k == 87) {
        menu = menu < 0 ? 0 : -1;
        full = 1;
        return;
    }
    if (!up && menu >= 0) {
        if (k == 1)
            menu = -1;
        if (k == 72)
            menu = (menu + 7) % 8;
        if (k == 80 || k == 15)
            menu = (menu + 1) % 8;
        if (k == 28)
            action(menu);
        full = 1;
        return;
    }
    if (scanmod & ALT) {
        if (up)
            return;
        const int codes[] = {33, 18, 20, 25, 31, 17, 32, 45};
        for (int i = 0; i < 8; i++)
            if (codes[i] == k) {
                action(i);
                return;
            }
        if (k == 35)
            launch(HANG, 0);
        if (k == 19)
            launch(RECOVER, 0);
        if (!exiting) {
            if (k >= 2 && k <= 10)
                change_workspace(k - 2, scanmod & SHIFT);
            if (k == 49)
                new_workspace();
            if (k == 14)
                close_workspace();
            if (k == 73 || k == 81)
                change_workspace(neighbor(k == 81), scanmod & SHIFT);
        }
        if (k == 38 && !exiting)
            save_workspace();
        if (k == 15 && local(frames)) {
            Frame *next = focus ? local(focus->next) : 0;
            select_frame(next ? next : local(frames));
            return;
        }
        if (k == 62)
            close_frame(focus, scanmod & SHIFT);
        if (k == 28 && focus)
            toggle(focus);
        if (k == 12)
            minimize(focus);
        if (k == 57)
            orientation = !orientation;
        if (k == 50)
            swap(focus, local(frames));
        if (k == 75 || k == 77)
            split = clamp(split + (k == 75 ? -4 : 4), 32, 68);
        if (k == 72 || k == 80)
            ratio = clamp(ratio + (k == 72 ? -4 : 4), 32, 68);
        full = 1;
        return;
    }
    if (!up && k == 1 && zoom && zoom->type == PLAYER) {
        toggle(zoom);
        return;
    }
    if (!focus)
        return;
    Event e = {up ? UPKEY : KEY, k, ch, scanmod, ext, 0, 0, 0};
    if (focus->term) {
        if (!up)
            focus->redraw |= termkey(focus->term, focus->id, e);
    } else
        send(focus, e);
}
static void scan(int b) {
    if (b == 224) {
        ext = 1;
        return;
    }
    int k = b & 127, up = b & 128;
    int mask = k == 56 ? ALT : k == 29 ? CTRL : (k == 42 || k == 54) ? SHIFT : 0;
    if (mask) {
        if (up)
            scanmod &= ~mask;
        else
            scanmod |= mask;
    } else {
        int slot = k + (ext ? 128 : 0);
        if (held[slot] == 2) {
            if (up)
                held[slot] = 0;
            ext = 0;
            return;
        }
        held[slot] = !up;
        key(k, up ? 0 : translate(k), up);
    }
    ext = 0;
}
static Frame *hit(void) {
    for (Frame *a = frames; a; a = a->next)
        if (shown(a) && mx >= a->x && mx < a->x + a->w && my >= a->y && my < a->y + a->h)
            return a;
    return 0;
}
static void mouse(int b) {
    static int q[4], n;
    if (!packets)
        return;
    if (time_ms() - lastmouse > 100)
        n = 0;
    lastmouse = time_ms();
    if (!n && (!(b & 8) || b & 192))
        return;
    q[n++] = b;
    if (n < packets)
        return;
    n = 0;
    int dx = q[1] - (q[0] & 16 ? 256 : 0), dy = q[2] - (q[0] & 32 ? 256 : 0);
    int wheel = packets == 4 ? (signed char)q[3] : 0;
    mark(mx, my, 14, 20);
    cursor = 1;
    mx = clamp(mx + dx * speed / 2, 0, W - 1);
    my = clamp(my - dy * speed / 2, 0, H - 1);
    int old = buttons;
    buttons = q[0] & 7;
    if (ignore_buttons) {
        ignore_buttons = buttons != 0;
        return;
    }
    int press = (buttons & 1) && !(old & 1), release = !(buttons & 1) && (old & 1);
    Frame *a = hit();
    if (capture) {
        Frame *p = capture;
        if (!buttons)
            capture = 0;
        send(p, (Event){old != buttons || wheel ? BUTTON : MOVE, mx - p->x - 1, my - p->y - BAR,
                        buttons, wheel, old, scanmod, 0});
        return;
    }
    if (menu >= 0) {
        if (my >= menu_y() + 8 && my < menu_y() + 264 && mx >= 8 && mx < 256) {
            menu = (my - menu_y() - 8) / 32;
            if (press)
                action(menu);
        } else if (press) {
            menu = -1;
            full = 1;
        }
        return;
    }
    if (release && (drag || dragbar)) {
        if (drag && a && drag != a) {
            swap(a, drag);
            mouse_swaps++;
        }
        drag = 0;
        dragbar = 0;
        return;
    }
    if (dragbar) {
        if (dragbar == 1)
            split = clamp(100 * (orientation ? my : mx) / (orientation ? H - PANEL : W), 32, 68);
        else
            ratio = clamp(100 * (orientation ? mx : my) / (orientation ? W : H - PANEL), 32, 68);
        full = 1;
        return;
    }
    if (drag)
        return;
    if (press && my >= H - PANEL && !(zoom && zoom->type == PLAYER)) {
        if (mx < 116)
            menu = 0;
        else if (mx >= W - 282 && mx < W - 186 && !exiting)
            change_workspace(neighbor(mx >= W - 234), 0);
        else if (mx >= W - 182 && mx < W - 140)
            ru = !ru;
        else
            for (Frame *p = local(frames); p; p = local(p->next))
                if (mx >= p->tab && mx < p->tab + p->tabw) {
                    if (p == focus)
                        minimize(p);
                    else
                        select_frame(p);
                    break;
                }
        panel = 1;
        return;
    }
    if (!a) {
        if (press && visible > 1) {
            int z = (orientation ? my : mx) - (orientation ? H - PANEL : W) * split / 100;
            if (z >= -5 && z <= 5)
                dragbar = 1;
            else if (visible == 3)
                dragbar = 2;
        }
        return;
    }
    if (press)
        select_frame(a);
    int x = mx - a->x, y = my - a->y;
    if (y < BAR) {
        if (press) {
            if (x >= a->w - 31)
                close_frame(a, 0);
            else if (x >= a->w - 55)
                toggle(a);
            else if (x >= a->w - 80)
                minimize(a);
            else
                drag = a;
        }
        return;
    }
    if (a->term) {
        if (wheel) {
            Term *p = a->term;
            p->scroll = clamp(p->scroll - 3 * wheel, 0, p->used);
            a->redraw = 1;
        }
    } else {
        if (press)
            capture = a;
        send(a, (Event){old != buttons || wheel ? BUTTON : MOVE, x - 1, y - BAR, buttons, wheel,
                        old, scanmod, 0});
    }
}
static void draw(void) {
    if (full) {
        layout();
        fill(0, 0, W, H, t.desk);
        if (!visible) {
            int x = W / 2 - 110, y = H / 2 - 46;
            icon(x, y, DEMO, t.accent);
            txt(x + 28, y, "RustOS   /   Фреймы", t.text);
            txt(x, y + 34, "F11  Меню     Alt+T  Терминал", t.dim);
        }
        for (Frame *a = frames; a; a = a->next)
            if (shown(a))
                decor(a, 0);
        mark(0, 0, W, H);
        panel = 1;
    }
    for (Frame *a = frames; a; a = a->next) {
        if (a->outline && shown(a))
            decor(a, 1);
        int x = a->x + 1, y = a->y + BAR, w = a->w - 2, h = a->h - BAR - 1;
        if (a->term) {
            // A restored background shell may produce output before its first layout.
            if (!a->term->rows)
                geometry(a->term, 660, 398, a->id);
            char data[4096];
            int n = gui(9, a->id, data, sizeof data, 0);
            int line_only = !a->redraw && !a->term->scroll;
            int old_y = a->term->y, old_base = a->term->base;
            if (n > 0) {
                for (int i = 0; i < n; i++)
                    if ((unsigned char)data[i] < 32)
                        line_only = 0;
                for (int i = 0; i < n; i++)
                    feed(a->term, (unsigned char)data[i]);
                a->redraw = 1;
            }
            if (a->redraw && shown(a)) {
                int single = line_only && old_y == a->term->y && old_base == a->term->base;
                terminal(a->term, x, y, w, h, focus == a, single);
                if (single)
                    mark(x, y + 7 + 16 * old_y, w, 16);
                else
                    mark(x, y, w, h);
                a->redraw = 0;
            }
            continue;
        }
        struct {
            int w, h, x, y, dx, dy, changed, pad;
            char name[96];
        } s;
        if (gui(4, a->id, &s, 0, 0) < 0)
            continue;
        if (s.changed || !a->opened) {
            copystr(a->title, s.name, 96);
            int first = !a->opened;
            if (first && a->type == TASKS)
                gui(19, a->id, 0, 0, 0);
            a->opened = 1;
            if (shown(a)) {
                decor(a, 1);
            }
            if (first) {
                layout();
                event(a, FOCUS, a == focus);
            }
        }
        if (a->type == PLAYER && a->visibility != 1 + shown(a)) {
            Event e = {.t = VISIBILITY, .a = shown(a)};
            if (!send(a, e))
                a->visibility = 1 + e.a;
        }
        if (!shown(a) || !s.w)
            continue;
        int l = a->redraw ? 0 : s.x, r = a->redraw ? 0 : s.y;
        int dx = min(a->redraw ? s.w : s.dx, w - l), dy = min(a->redraw ? s.h : s.dy, h - r);
        if (dx > 0 && dy > 0) {
            Event spec = {l, r, dx, dy, x + l, y + r, 0, 0};
            if (!gui(5, a->id, &spec, (uintptr_t)canvas, 0))
                mark(x + l, y + r, dx, dy);
        }
        a->redraw = 0;
    }
    if (panel && !(zoom && zoom->type == PLAYER))
        dock();
    if (wizard && (full || dirty)) draw_install();
    full = panel = 0;
    flush();
}
int app_main(int argc, char **argv, char **env) {
    (void)env;
    long m = gui(0, 1, 0, 0, 0);
    if (m < 0)
        return fail("startx: no free VBE display; use ./run.sh --live --gui\n");
    mode = (m >> 32) & 255;
    packets = (m >> 40) & 15;
    memory("idle");
    if (!surface(m & 65535, (m >> 16) & 65535))
        return fail("startx: out of memory\n");
    print("desktop VBE ");
    number(W);
    print("x");
    number(H);
    print("x");
    number(mode);
    print(" mouse=");
    number(packets);
    print(" VRAM=");
    number((m >> 44) * H / 1024);
    print(" KiB\n");
    native_w = W;
    native_h = H;
    preferences();
    mx = W / 2;
    my = H / 2;
    if (argc > 1) {
        for (int i = 1; i < argc; i++)
            if (argv[i][0] == '/')
                launch(DEMO, argv[i]);
    } else {
        if (!restore_workspace()) {
            launch(FILES, 0);
            launch(EDIT, "/guide.txt");
            launch(TERM, 0);
        }
        if (gui(40,0,0,0,0)>0)
            launch(RECOVER,0);
    }
    int logged = 0;
    for (;;) {
        for (int i = 0; i < 96; i++) {
            int n = gui(1, 0, 0, 0, 0);
            if (!n)
                break;
            if (n == 1025) {
                if (drag || dragbar) print("pointer disconnected: drag cancelled\n");
                if (capture) send(capture, (Event){BUTTON, mx - capture->x - 1, my - capture->y - BAR, 0, 0, buttons, scanmod, 0});
                capture = 0;
                ignore_buttons = buttons = dragbar = 0;
                drag = 0;
                lastmouse = 0;
            } else if (n == 1024) {
                cancel_pointer();
                for (int k = 0; k < 256; k++)
                    held[k] = 0;
                scanmod = ext = buttons = dragbar = 0;
                drag = 0;
                warn("Переполнение очереди ввода");
            } else if (n >= 768) {
                if (!wizard) mouse(n - 768);
            }
            else if (n >= 512) {
                scan(n - 512);
            } else {
                int b = n - 256;
                if (wizard)
                    install_key(b == 13 ? 28 : b == 27 ? 1 : b == 8 ? 14 : 0, b);
                else if (b == 29)
                    action(7);
                else if (b == 12)
                    memory("sample");
                else if (focus && focus->term) {
                    char c = b == 13 ? 10 : b;
                    gui(10, focus->id, &c, 1, 0);
                } else
                    key(b == 13 ? 28 : b == 27 ? 1 : 0, b == 13 ? 10 : b, 0);
            }
        }
        Frame *doc = 0;
        for (Frame **p = &frames; *p;) {
            Frame *a = *p;
            int status = observe(a->id, 0);
            if (status != 256 && status != 257) {
                reaped(p, status);
                continue;
            }
            if (a->type == EDIT)
                doc = a;
            p = &a->next;
        }
        char req[513];
        uint32_t requester = 0;
        int count = gui(13, 0, req, 512, (uintptr_t)&requester);
        if (count > 0) {
            req[count] = 0;
            if (req[0] == '/' || ((req[0] == ':' || req[0] == '%' || req[0] == '+') && req[1] == '/')) {
                launch(req[0] == '+' ? PLAYER : req[0] == ':' ? VIEWER : req[0] == '%' ? WEB : EDIT, req + (req[0] != '/'));
                gui(53, 0, 0, 0, 0);
            }
            int save = req[0] == '$' && (count == 1 || count == 5);
            uint32_t generation = 0;
            if (save && count == 5)
                for (int i = 0; i < 4; ++i)
                    generation |= (uint32_t)(unsigned char)req[1 + i] << (8 * i);
            if ((count == 1 || save) && focus && (uint32_t)focus->id == requester && !exiting) {
                if (req[0] == '?' || req[0] == '^' || (req[0] == '~' && focus->type == WEB))
                    launch(FILES, req);
                if ((req[0] == '=' && focus->type == EDIT) || (req[0] == '$' && focus->type == WEB)) {
                    char args[24] = "=", digits[22];
                    args[0] = req[0];
                    copystr(args + 1, dec(digits + 22, requester), sizeof args - 1);
                    if (!launch(FILES, args)) {
                        if (save)
                            event(focus, DOWNLOAD_PICKED, generation);
                    } else {
                        focus->pick_generation = generation;
                        if (gui(49, focus->id, (void *)(uintptr_t)generation, save, requester) < 0) {
                            close_frame(focus, 1);
                            warn("Документ уже закрыт");
                        }
                    }
                }
            } else if (save) {
                // Focus may move after GUI 25 but before the WM reads it.
                for (Frame *a = frames; a; a = a->next)
                    if ((uint32_t)a->id == requester && a->type == WEB)
                        event(a, DOWNLOAD_PICKED, generation);
            }
            if (req[0] == '!')
                exiting = 0;
            if (req[0] == '@') {
                preferences();
                for (Frame *a = frames; a; a = a->next)
                    a->notified = 0;
                full = 1;
            }
        }
        if (!exiting)
            closing = 0;
        else if (!doc)
            break;
        else if (!closing && !capture && !drag && !dragbar) {
            change_workspace(doc->desk, 0);
            closing = doc;
            select_frame(doc);
            zoom = doc;
            full = 1;
            close_frame(doc, 0);
        }
        if (until && time_ms() >= until) {
            until = 0;
            panel = 1;
        }
        if (time_ms() >= nettime) {
            int old = net.address;
            net_info(&net);
            int tm = gui(14, 0, 0, 0, 0);
            panel |= tm != clockmin || net.address != (U)old;
            clockmin = tm;
            nettime = time_ms() + 1000;
            if (logged == 1)
                memory("ready");
            logged++;
        }
        draw();
        gui(3, 0, 0, 0, nettime);
    }
    memory("closing");
    return 0;
}
