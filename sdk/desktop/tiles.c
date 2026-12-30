#include "gui.h"
#include "http.h"

static int role, light, ru, speed, depth, modal, hot, done, dirty = 1, focused;
static int small, native;
static char entry[512], message[96], path[512];
static const char *prompt;
static uint64_t timer;
static void status(const char *msg) {
    copystr(message, msg, 96);
    dirty = 1;
}
static void result(int r) {
    status(r >= 0               ? "Готово"
           : r == -ENOMEM       ? "Недостаточно памяти"
           : r == -EBUSY        ? "Файл занят или защищён точкой"
           : r == -EUNCONFIRMED ? "Запись не подтверждена. Перезагрузите"
           : r == -EIO          ? "Ошибка диска. Проверьте копию тома"
           : r == -ENOSPC       ? "Недостаточно места"
           : r == -EEXIST       ? "Имя занято"
           : r == -ENOENT       ? "Файл не найден"
                                : "Ошибка операции");
}
static void foot(const char *text) {
    fill(0, H - 28, W, 28, t.bar);
    label(12, H - 22, *message ? message : text, W - 6, *message ? t.accent : t.dim);
}
static void dialog(int kind, const char *q, const char *value) {
    modal = kind;
    hot = 0;
    entry[0] = 0;
    if (value)
        copystr(entry, value, sizeof entry);
    prompt = q;
    dirty = 1;
}
enum {
    MKDIR = 1,
    NEWFILE,
    MOVEFILE,
    COPYFILE,
    DELETEFILE,
    FINDTEXT,
    UNSAVED,
    KILLPROC,
    RESTORE,
    DROP
};
static void modal_draw(void) {
    int l =
        modal == UNSAVED || modal == DELETEFILE || modal == KILLPROC || modal == DROP ? 80 : 111;
    int w = min(W - 10, 408), x = (W - w) / 2, y = max(0, (H - l) / 2);
    l = min(l, H);
    fill(x, y, w, l, t.panel);
    border(x, y, w, l, t.accent);
    label(x + 12, y + 6, prompt, x + w - 8, t.text);
    if (modal <= COPYFILE || modal == FINDTEXT || modal == RESTORE)
        field(x + 10, y + 28, w - 20, entry);
    int count = modal == UNSAVED ? 3 : 2;
    int step = (w - 14) / count;
    for (int i = 0; i < count; i++)
        button(x + 9 + step * i, y + l - 32, step - 4,
               i == count - 1                         ? "Отмена"
               : i == 1                               ? "Не сохранять"
               : modal == UNSAVED                     ? "Сохранить"
               : modal == DELETEFILE || modal == DROP ? "Удалить"
                                                      : "OK",
               i == hot);
}
static void dismiss(void) {
    modal = 0;
    gui(25, 0, "!", 1, 0);
}
static int textkey(Event e, char *s, int cap) {
    int n = len(s);
    if (e.b == 8) {
        if (n) {
            do
                n--;
            while (n > 0 && (s[n] & 192) == 128);
            s[n] = 0;
        }
        return 1;
    }
    if (e.b == 22) {
        char buf[4096];
        int r = gui(24, 0, buf, 4096, 0);
        if (r > 0 && n + r < cap) {
            for (int i = 0; i < r; i++)
                s[n++] = buf[i];
            s[n] = 0;
        }
        return 1;
    }
    if (e.b >= 32 && n + 4 < cap) {
        s[n + encode(e.b, s + n)] = 0;
        return 1;
    }
    return 0;
}
static int click(Event e) { return e.t == BUTTON && (e.c & 1) && !(e.e & 1); }
#include "edit.h"
#include "files.h"
#include "recover.h"
#include "utilities.h"
static void answer(Event e) {
    int count = modal == UNSAVED ? 3 : 2;
    int l = min(H, modal >= DELETEFILE && modal != FINDTEXT && modal != RESTORE ? 80 : 111),
        w = min(W - 10, 408);
    if (e.t == KEY) {
        if (e.a == 1) {
            dismiss();
            return;
        }
        if (e.a == 15 || e.a == 77 || e.a == 75) {
            hot = (hot + (e.a == 75 ? count - 1 : 1)) % count;
            return;
        }
        if (e.a != 28 && e.b != 10) {
            if (modal <= COPYFILE || modal == FINDTEXT || modal == RESTORE)
                textkey(e, entry, sizeof entry);
            return;
        }
    } else if (click(e) && e.b >= (H + l) / 2 - 32 && e.b < (H + l) / 2 - 6 &&
               e.a >= (W - w) / 2 + 9 && e.a < (W + w) / 2 - 8) {
        hot = (e.a - (W - w) / 2 - 9) / max(1, (w - 14) / count);
    } else
        return;
    if (hot >= count - 1) {
        dismiss();
        return;
    }
    int k = modal;
    modal = 0;
    if (k == UNSAVED) {
        if (hot) {
            int r = gui(36, 0, 0, 0, 0);
            if (r < 0)
                result(r);
            else
                done = 1;
        } else
            done = save_doc();
        if (!done)
            dismiss();
    } else if (k == RESTORE || k == DROP)
        recovery_action(k);
    else if (k == FINDTEXT)
        search();
    else if (k == KILLPROC) {
        result(gui(26, process, 0, 0, 0));
    } else
        file_action(k);
}
static void update(Event e) {
    dirty = 1;
    if (e.t == CLOSE) {
        if (role == WEB)
            web_cancel();
        if (role == EDIT && modified) {
            dialog(UNSAVED, "Сохранить изменения?", 0);
            return;
        }
        done = 1;
        return;
    }
    if (e.t == SIZE) {
        if (!surface(e.a, e.b)) {
            call(SYS_EXIT, ENOMEM, 0, 0, 0, 0);
            return;
        }
        light = e.c;
        ru = e.d;
        speed = e.e;
        depth = e.f;
        native = e.g >> 16;
        small = native == 1024 && (e.g & 65535) == 800;
        theme(light);
        return;
    }
    if (e.t == PAINT)
        return;
    if (e.t == FOCUS) {
        focused = e.a;
        dirty = role == EDIT;
        return;
    }
    if (e.t == OVERFLOW) {
        status("Очередь ввода переполнена");
        return;
    }
    if (e.t == UPKEY || !W || (e.t == MOVE && !(role == EDIT && (e.c & 1)))) {
        dirty = 0;
        return;
    }
    if (e.t == KEY || click(e))
        message[0] = 0;
    if (modal) {
        answer(e);
        return;
    }
    switch (role) {
    case RECOVER:
        recovery_event(e);
        break;
    case FILES:
        file_event(e);
        break;
    case EDIT:
        edit_event(e);
        break;
    case TASKS:
        task_event(e);
        break;
    case SETTINGS:
        setting_event(e);
        break;
    case WEB:
        web_event(e);
        break;
    }
}
static void paint(void) {
    fill(0, 0, W, H, t.bg);
    switch (role) {
    case RECOVER:
        recovery_draw();
        break;
    case FILES:
        file_draw();
        break;
    case EDIT:
        edit_draw();
        break;
    case TASKS:
        task_draw();
        break;
    case SETTINGS:
        setting_draw();
        break;
    case WEB:
        web_draw();
        break;
    }
    if (modal)
        modal_draw();
    publish(0, 0, W, H);
    dirty = 0;
}
int app_main(int argc, char **argv, char **env) {
    (void)env;
    if (argc == 3 && argv[1][0] == 'g')
        return web_fetch(argv[2]);
    if (argc < 3 || argv[1][0] < '0' || argv[1][0] > '8')
        return 1;
    role = argv[1][0] - '0';
    if (title(names[role]) < 0)
        return fail("Open from RustOS desktop\n");
    if (role == FILES)
        copystr(path, "/", 512);
    if (role == EDIT) {
        int r = edit_open(argv[2]);
        if (r < 0)
            return -r;
    }
    if (role == WEB)
        copystr(url, "http://10.0.2.2:8080/hello", 512);
    if (role == HANG)
        for (;;)
            __asm__ volatile("pause");
    while (!done) {
        Event e;
        if (gui(21, 0, &e, 0, timer ? timer : UINT64_MAX) < 0)
            return 1;
        timer = 0;
        update(e);
        if (done)
            break;
        if (role == EDIT) {
            checkpoint();
            timer = due;
        }
        if (W && dirty)
            paint();
        if ((role == TASKS && !modal) || busy || loading)
            timer = time_ms() + (busy ? 10 : loading ? 50 : 1000);
    }
    return 0;
}
