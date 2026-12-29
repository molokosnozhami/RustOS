static int process, choice, task_sel, task_top;
static uint64_t ticks, idle;
static int load;
static char url[512], body[4097];
static int loading;
static void task_draw(void) {
    uint64_t m[16];
    info(0, 0, m);
    if (m[8] > ticks) {
        load = 100 - 100 * (m[10] - idle) / (m[8] - ticks);
        idle = m[10];
        ticks = m[8];
    }
    int k = txt(10, 9, "RAM ", t.dim);
    k = num(k, 9, m[0] - m[1], t.text);
    k = txt(k, 9, " KiB    CPU ", t.dim);
    k = num(k, 9, load, t.accent);
    txt(k, 9, "%", t.dim);
    txt(10, 35, "PID    Имя", t.dim);
    txt(W - 96, 35, "KiB    мс", t.dim);
    int n = 0, id = 0, cap = max(1, (H - 92) / 23);
    // Keep the confirmed PID stable if another row exits during the dialog.
    if (!modal)
        process = 0;
    task_sel = max(0, task_sel);
    task_top = clamp(task_top, task_sel - cap + 1, task_sel);
    do {
        if (info(2, id, m) < 0)
            break;
        id = m[5];
        if (n >= task_top && n < task_top + cap) {
            int y = 57 + 23 * (n - task_top);
            if (n == task_sel) {
                fill(5, y - 3, W - 10, 22, t.sel);
                if (!modal)
                    process = m[0];
            }
            num(10, y, m[0], t.dim);
            label(66, y, (char *)(m + 12), W - 105, t.text);
            num(W - 96, y, m[3], t.text);
            num(W - 42, y, m[4], t.dim);
        }
        n++;
    } while (id && n < task_top + cap + 1);
    task_sel = min(task_sel, max(0, n - 1));
    foot("Del  Завершить процесс");
}
static void task_event(Event e) {
    if (e.t == KEY) {
        if (e.a == 72)
            task_sel--;
        if (e.a == 80)
            task_sel++;
        if (e.a == 83 && process)
            dialog(KILLPROC, "Завершить процесс?", 0);
    }
    if (click(e)) {
        if (e.b >= H - 28 && process)
            dialog(KILLPROC, "Завершить процесс?", 0);
        else if (e.b >= 54)
            task_sel = task_top + (e.b - 54) / 23;
    }
}
static void setting_draw(void) {
    const char *opts[] = {"Палитра", "Клавиатура", "Скорость мыши", "Рабочая область"};
    int step = min(37, (H - 35) / 4);
    for (int i = 0; i < 4; i++) {
        int y = 6 + i * step;
        if (choice == i) {
            fill(8, y, W - 16, step, t.sel);
            fill(8, y, 3, step, t.accent);
        }
        txt(19, y + 6, opts[i], t.text);
        int x = max(W - 151, 138);
        if (i == 2)
            num(x, y + 6, speed, t.accent);
        else
            txt(x, y + 6,
                i == 0                   ? (light ? "Светлая" : "Тёмная")
                : i == 1                 ? (ru ? "RU" : "EN")
                : small || native == 800 ? "800x600"
                                         : "1024x768",
                i == 3 && native == 800 ? t.dim : t.accent);
    }
    if (H >= 208)
        txt(17, 162, depth == 16 ? "VBE  /  RGB 565" : "VBE  /  XRGB 8888", t.dim);
    foot("Tab выбор   Enter применить");
}
static void setting_event(Event e) {
    if (e.t == KEY && (e.a == 15 || e.a == 80 || e.a == 72)) {
        choice = (choice + (e.a == 72 ? 3 : 1)) % 4;
        return;
    }
    if (click(e))
        choice = clamp((e.b - 6) / max(1, min(37, (H - 35) / 4)), 0, 3);
    else if (e.t != KEY || !(e.a == 28 || e.a == 57))
        return;
    if (choice == 3 && native == 800) {
        status("Режим задаётся при загрузке");
        return;
    }
    if (choice == 0)
        light = !light;
    if (choice == 1)
        ru = !ru;
    if (choice == 2)
        speed = speed % 4 + 1;
    if (choice == 3)
        small = !small;
    char conf[] = "light=0\nru=0\nspeed=2\nsmall=0\n";
    conf[27] += small;
    conf[6] += light;
    conf[11] += ru;
    conf[19] = speed + '0';
    int r = call(SYS_SPOOL, 3, (uintptr_t)conf, sizeof conf - 1, 0, 0);
    if (r >= 0)
        r = call(SYS_SPOOL, 4, (uintptr_t)"/desktop.conf", 13, 0, 0);
    if (r < 0)
        call(SYS_SPOOL, 0, 0, 0, 0, 0);
    else
        r = gui(25, 0, "@", 1, 0);
    result(r);
}
static void web_draw(void) {
    field(10, 10, W - 84, url);
    button(W - 67, 11, 57, "GET", 1);
    int x = 13, y = 58;
    const char *s = body;
    while (*s && y < H - 47) {
        U c = rune(&s);
        if (c == '\n' || x + 8 > W - 10) {
            x = 13;
            y += LH;
        }
        if (c >= 32) {
            glyph(x, y, c, t.text);
            x += CW;
        }
    }
    foot("HTTP   /   Enter для загрузки");
}
// The child always writes at most one pipe's capacity. The window can
// therefore wait for its exit asynchronously, then read without blocking.
static int web_fetch(const char *address) {
    Http h;
    int r = http_open(&h, address), n = 0;
    if (r >= 0) {
        while (n < 4096) {
            const unsigned char *p;
            r = http_read(&h, &p);
            if (r <= 0)
                break;
            for (int k = 0; k < r && n < 4096; k++)
                body[n++] = p[k];
        }
        http_close(&h);
    }
    if (r == -ENODEV || r == -ENETUNREACH || r == -ENETDOWN)
        return 2;
    return r < 0 || write_all(1, body, n) < 0;
}
static int web_fd;
static void web_cancel(void) {
    if (!loading)
        return;
    group(loading, 4);
    observe(loading, 0);
    if (web_fd >= 0)
        close(web_fd);
    loading = 0;
    status("Отменено");
    print("HTTP window: cancelled\n");
}
static void web_event(Event e) {
    if (loading) {
        if (e.t == KEY && e.a == 1) {
            web_cancel();
            return;
        }
        int r = observe(loading, 0);
        if (r == 256 || r == 257) {
            if (e.t == TIMER)
                dirty = 0;
            else
                status("Загрузка... Esc отменить");
            return;
        }
        int n = !r ? read(web_fd, body, sizeof body - 1) : -1;
        close(web_fd);
        loading = 0;
        if (n < 0) {
            status(r == 2 ? "Нет сети" : "Ошибка HTTP");
            print("HTTP window: error\n");
        } else {
            body[n] = 0;
            status(n == 4096 ? "Первые 4 КиБ" : "Получено");
            print("HTTP window: received ");
            number(n);
            print(" bytes\n");
        }
    } else if ((e.t == KEY && e.a == 28) || (click(e) && e.b < 42 && e.a >= W - 73)) {
        char args[15 + sizeof url] = "/bin/tiles\0get";
        copystr(args + 15, url, sizeof url);
        int id = call(SYS_PREPARE, (uintptr_t)args, 16 + len(url), (uintptr_t)args, 0, 0);
        if (id < 0) {
            result(id);
            return;
        }
        loading = id;
        web_fd = call(SYS_CONNECT, 0, id, 0, 0, 0);
        if (web_fd < 0 || group(id, 2) < 0) {
            web_cancel();
            status("Ошибка запуска HTTP");
            return;
        }
        status("Загрузка... Esc отменить");
    } else if (e.t == KEY && e.b == 21)
        url[0] = 0;
    else if (e.t == KEY)
        textkey(e, url, sizeof url);
}
