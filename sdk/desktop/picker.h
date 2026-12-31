// The caller never lists a directory or receives the chosen path.
// Save exports a copy; editing state and stage-07 checkpoints stay live.
static int picking, pick_download, picker_editor, pick_name, pick_confirm, pick_cancel;
static char pick_leaf[57], pick_path[512];
static long pick_object;

// A superseded dialog can outlive its tab. Echo a generation, not a pointer
// or an authority: only GUI 62 can confirm that the user granted a save.
static uint32_t browser_pick_generation;
static inline int browser_pick_save(void) {
    uint32_t next = browser_pick_generation + 1;
    if (!next)
        next = 1;
    unsigned char req[5] = {'$', next, next >> 8, next >> 16, next >> 24};
    int r = gui(25, 0, req, sizeof req, 0);
    if (r >= 0)
        browser_pick_generation = next;
    return r;
}
static inline int browser_pick_current(Event e) {
    return (uint32_t)e.a == browser_pick_generation;
}

static void picker_start(const char *arg) {
    if (role != FILES)
        return;
    if ((*arg == '=' || *arg == '$') && (picker_editor = integer(arg + 1)) > 0) {
        picking = '=';
        pick_download = *arg == '$';
        pick_name = 1;
    } else if ((*arg == '?' || *arg == '^' || *arg == '~') && !arg[1])
        picking = *arg;
}

static int picker_open(const char *s, int mode) {
    char req[512];
    if (!join(req, sizeof req, mode == PLAYER ? "+" : mode == WEB ? "%" : mode == VIEWER ? ":" : "", s))
        return -E2BIG;
    int r = gui(52, 0, (void *)s, len(s), 0);
    if (r < 0)
        return r;
    r = gui(25, 0, req, len(req), 0);
    if (r < 0)
        gui(53, 0, 0, 0, 0);
    return r;
}

static void picker_buttons(void) {
    int w = (W - 20) / 2;
    const char *action = picking == '=' ? "Имя файла" : picking == '^' ? "Читать" : picking == '~' ? "Браузер" : "Редактировать";
    button(10, 53, w - 3, action, 1);
    button(10 + w, 53, w, "Отмена", 0);
}

// Wrap the whole path before permitting confirmation. If the frame is too
// small even for that, the user must enlarge it first (Alt+Enter).
static int picker_fits(void) {
    const char *s = pick_confirm ? pick_path : path;
    int cols = max(1, (W - 28) / CW);
    return W >= 160 && H >= 112 + LH * max(1, (width(s) / CW + cols - 1) / cols);
}
static void picker_panel(void) {
    fill(0, 0, W, H, t.panel);
    if (!picker_fits()) {
        label(8, 8, "Alt+Enter", W, t.accent);
        foot("Esc: отмена");
        return;
    }
    const char *s = pick_confirm ? pick_path : path;
    label(12, 8, pick_confirm ? (pick_object ? "Заменить файл?" : "Создать файл?")
                             : "Папка и имя файла", W - 8, t.accent);
    int x = 14, y = 31;
    while (*s) {
        if (x + CW > W - 14) {
            x = 14;
            y += LH;
        }
        glyph(x, y, rune(&s), t.text);
        x += CW;
    }
    if (!pick_confirm)
        field(10, y + LH, W - 20, pick_leaf);
    int w = (W - 20) / 2;
    button(10, H - 59, w - 3, pick_confirm ? (pick_object ? "Заменить" : "Создать")
                                            : "Далее", !pick_cancel);
    button(10 + w, H - 59, w, "Отмена", pick_cancel);
    foot(pick_confirm ? "Tab: выбор   Enter: OK   Esc: отмена" : "Tab: папка   Esc: отмена");
}

static void picker_cancel(void) {
    if (pick_confirm)
        gui(51, picker_editor, 0, 0, 0);
    done = 1;
}

static void picker_accept(void) {
    if (!picker_fits()) {
        status("Разверните: Alt+Enter");
        return;
    }
    if (pick_confirm) {
        if (pick_cancel) {
            picker_cancel();
            return;
        }
        long r = gui(48, picker_editor, pick_path, len(pick_path), pick_object);
        if (r >= 0) {
            done = 1;
            return;
        }
        gui(51, picker_editor, 0, 0, 0);
        pick_confirm = pick_cancel = 0;
        result(r);
        return;
    }
    if (!*pick_leaf || !join(pick_path, sizeof pick_path, path, pick_leaf)) {
        status("Проверьте имя");
        return;
    }
    for (const unsigned char *p = (const unsigned char *)pick_leaf; *p; p++)
        if (*p == '/' || *p < 32 || *p == 127) {
            status("Нужно имя без пути");
            return;
        }
    pick_object = gui(50, picker_editor, pick_path, len(pick_path), 0);
    if (pick_object < 0) {
        result(pick_object);
        return;
    }
    pick_confirm = 1;
    pick_cancel = pick_object != 0; // Repeated Enter cannot overwrite.
}

static void picker_panel_event(Event e) {
    if (click(e) && e.b >= H - 59 && e.b < H - 35 && e.a >= 10 && e.a < W - 10) {
        if (e.a >= 10 + (W - 20) / 2)
            picker_cancel();
        else {
            pick_cancel = 0;
            picker_accept();
        }
    } else if (e.t == KEY) {
        if (e.a == 1)
            picker_cancel();
        else if (e.a == 28)
            picker_accept();
        else if (pick_confirm && (e.a == 15 || e.a == 75 || e.a == 77))
            pick_cancel = !pick_cancel;
        else if (!pick_confirm) {
            if (e.a == 15)
                pick_name = 0;
            else if (e.b == 21)
                pick_leaf[0] = 0;
            else if (e.b == 8 || e.b >= 32) {
                char next_name[64];
                copystr(next_name, pick_leaf, sizeof next_name);
                if (textkey(e, next_name, sizeof next_name) && len(next_name) <= 56)
                    copystr(pick_leaf, next_name, sizeof pick_leaf);
                else
                    status("Предел: 56 байт");
            }
        }
    }
}

static int picker_input(Event e) {
    if (e.t == TIMER)
        return 0;
    if (!picking) {
        if (role == WEB && e.t == KEY && (e.c & CTRL) && e.b == 15) {
            int r = gui(25, 0, "~", 1, 0);
            if (r < 0)
                result(r);
            return 1;
        }
        if (e.t != KEY || (role != EDIT && role != FILES && role != RECOVER && role != VIEWER))
            return 0;
        const char *req = e.b == 15 ? (role == VIEWER ? "^" : "?")
                          : e.b == 18 ? "^"
                          : role == VIEWER && e.b == 5 ? "?"
                          : role == EDIT && e.b == 19 && (e.c & SHIFT) ? "=" : 0;
        if (!req)
            return 0;
        int r = gui(25, 0, (void *)req, 1, 0);
        if (r < 0)
            result(r);
        return 1;
    }
    if (pick_name) {
        picker_panel_event(e);
        return 1;
    }
    // Forward only navigation to the ordinary Files view, never mutations.
    if (click(e) && e.b >= 45 && e.b < 80) {
        if (e.b >= 53 && e.b < 77 && e.a >= 10 && e.a < W - 10) {
            if (e.a >= 10 + (W - 20) / 2)
                done = 1;
            else if (picking == '=')
                pick_name = 1;
            else
                file_event((Event){.t = KEY, .a = 28});
        }
        return 1;
    }
    if (e.t != KEY)
        return 0;
    switch (e.a) {
    case 1:
        done = 1;
        return 1;
    case 15:
        if (picking == '=')
            pick_name = 1;
        return 1;
    case 14: case 28: case 72: case 73: case 75: case 80: case 81:
        return 0;
    default:
        return 1;
    }
}
