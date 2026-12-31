// Trusted launch path only chooses a document. The decoder/UI will not
// even inspect its header unless invoked with exactly the scoped profile.
#include "common.h"
#include "desktop/gui.h"
#include "sound.h"

static intptr_t unwind[5];
static int error13;
static _Noreturn void stop13(int e) {
    error13 = e;
    __builtin_longjmp(unwind, 1);
}
static void loading13(int percent);
#include "ps.h"
#include "decode.h"

static int headless, active, ask, paused, ended, hidden, running, repaint = 1;
static int muted, volume = 80, pending, stop_hidden, background_pause;
static long progress_ms;
static uint64_t progress_frames;
static PcmStatus pcm;
static long base, now, origin, poll_at, pending_time, started_at;
static long sent, skipped, unseen, seeks, convert_ms, publish_ms;
static long first_av, last_av, worst_av, worst_gap, last_send;
static uint64_t deferred[24];
static int retry;
static void send_report(void) {
    retry = gui(64, 0, deferred, sizeof deferred, 0) == -EAGAIN;
}
static void report13(int event) {
    uint64_t v[] = {event, time_ms(), now / 48, total * TPF / 48, total, decoded, sent, skipped,
                    unseen, worst_av, last_av, pcm.underruns, read_ms, decode_ms, convert_ms,
                    event == 12 ? error13 : event == 7 ? muted ? 0 : volume : publish_ms,
                    first_av, worst_gap, pcm.played, muted, volume, seeks, vw, vh};
    memcpy(deferred, v, sizeof v);
    send_report();
}

static int stamp(int x, int y, long samples) {
    int sec = samples / 48000;
    x = num(x, y, sec / 60, t.text);
    x = txt(x, y, sec % 60 < 10 ? ":0" : ":", t.dim);
    return num(x, y, sec % 60, t.text);
}
static void draw13(void) {
    if (headless || hidden || !W)
        return;
    long start = time_ms();
    int bar = H - 31;
    if (repaint)
        fill(0, 0, W, H, 0x070c12);
    int w = max(1, min(W, bar * vw / vh)), h = max(1, w * vh / vw);
    int l = (W - w) / 2, top = (bar - h) / 2;
    // With no B pictures the previous reference is still owned by the
    // decoder as frame_forward while frame_backward is one picture early.
    // Repaint the *visible* picture on pause/resize, never the future one.
    plm_frame_t *shown = pending && frame ? &video->frame_forward : frame;
    if (shown && !ask && bar > 0) {
        // BT.601 limited-range YCbCr directly into the actual window.
        // No full-resolution RGB intermediate. Reuse duplicated scanlines.
        int xs[1024], prior = -1;
        for (int i = 0; i < w; ++i)
            xs[i] = i * vw / w;
        for (int j = 0; j < h; ++j) {
            U *dst = canvas + (top + j) * W + l;
            int y = j * vh / h;
            if (prior == y) {
                memcpy(dst, dst - W, w * 4);
                continue;
            }
            prior = y;
            const uint8_t *lum = shown->y.data + y * shown->y.width;
            const uint8_t *cb = shown->cb.data + (y / 2) * shown->cb.width;
            const uint8_t *cr = shown->cr.data + (y / 2) * shown->cr.width;
            for (int i = 0; i < w; ++i) {
                int x = xs[i], a = cb[x / 2] - 128, b = cr[x / 2] - 128;
                int z = (lum[x] - 16) * 298 + 128;
                dst[i] = (plm_clamp((z + 409 * b) >> 8) << 16) |
                         (plm_clamp((z - 100 * a - 208 * b) >> 8) << 8) |
                         plm_clamp((z + 516 * a) >> 8);
            }
        }
    }
    if (ask) {
        txt(10, bar / 2 - 22, ask == EBUSY ? "Звук занят" : "Нет аудиоустройства", t.warn);
        txt(10, bar / 2 + 3, "Пробел: смотреть без звука", t.text);
    }
    fill(0, bar, W, 31, t.panel);
    fill(0, bar, W, 3, t.line);
    fill(0, bar, min(W, now * W / (total * TPF)), 3, t.accent);
    int y = bar + 9;
    int x = txt(8, y, ended ? "Конец" : paused ? "Пауза" : "Пуск", t.accent);
    x = stamp(x + 10, y, now);
    x = stamp(txt(x, y, "/", t.dim), y, total * TPF);
    if (!active && !ended)
        txt(x + 12, y, "Без звука", t.dim);
    else if (muted)
        txt(x + 12, y, "M: выкл", t.warn);
    else
        txt(num(x + 12, y, volume, t.text), y, "%", t.dim);
    if (W >= 455)
        txt(W - 198, y, ended ? "Пробел: сначала" : stop_hidden ? "B: фон выкл  Alt+Enter" : "B: фон вкл   Alt+Enter", t.dim);
    long pub = time_ms();
    convert_ms += pub - start;
    if (publish(0, 0, W, H) < 0)
        stop13(EIO);
    publish_ms += time_ms() - pub;
    repaint = 0;
}

static void position(void) {
    if (active && pcm_status(&pcm) < 0)
        stop13(EIO);
    if (running && !paused && !ended)
        now = active ? base + (long)pcm.played : origin + time_ms() * 48;
    if (now > total * TPF)
        now = total * TPF;
}
static void reset_play(long target) {
    if (active && pcm_reset() < 0)
        stop13(EIO);
    if (target < 0)
        target = 0;
    if (target >= total)
        target = total - 1;
    base = now = target * TPF;
    running = ended = pending = 0;
    progress_ms = time_ms();
    pcm = (PcmStatus){0};
    repaint = 1;
    reset13(target, active);
    last_send = 0;
}
static int open_sound(void) {
    long r = pcm_open();
    if (r < 0 && r != -ENODEV && r != -EBUSY)
        stop13(-r);
    if (r < 0)
        return -r;
    active = 1;
    if (pcm_volume(muted ? 0 : volume) < 0)
        stop13(EIO);
    return 0;
}
static void done_sound(void) {
    if (active)
        pcm_close();
    active = 0;
}
// AC97: one MP2 block per descriptor (1152 stereo frames, 24 ms).
// Keep at least one of the 32 DMA slots free: the current descriptor
// can be partially consumed, including a trimmed first block after seek.
// Reading audio also queues *compressed* video. Retain the shorter lead
// when video is already well ahead or we fell back to the small arena.
static uint64_t ahead13(void) {
    if (video_kib < 256 || plm_buffer_get_remaining(vbuf) > vbuf->capacity / 3)
        return 15 * MP2;
    return 30 * MP2;
}
static int needs_audio(void) {
    // Start/refill urgently five blocks below the high-water mark.
    return active && !audio_eof && pcm.free > 2048 && pcm.queued + 5 * MP2 < ahead13();
}
// Decode ahead by one picture. Pause never advances the master clock.
// On overload drop the conversion, not the reference decode.
static void step13(void) {
    if (ended || ask) {
        if (repaint)
            draw13();
        return;
    }
    position();
    if (!active || paused || !running || !pcm.queued || progress_frames != pcm.played) {
        progress_frames = pcm.played;
        progress_ms = time_ms();
    } else if (time_ms() - progress_ms > 2000) {
        // A PCI function may exist even without a working host backend.
        done_sound();
        if (headless)
            stop13(ETIMEDOUT);
        ask = ENODEV;
        running = 0;
        repaint = 1;
        report13(10);
        draw13();
        return;
    }
    for (int n = 0; n < 6 && !audio_eof && pcm.free > 2048 && pcm.queued < ahead13(); ++n) {
        sound_frame(base);
        position();
    }
    if (!pending && next_frame < total && (!paused || !frame || next_frame * TPF <= base)) {
        pending_time = next_frame * TPF;
        picture();
        if (pending_time < base)
            return; // seek preroll
        pending = 1;
    }
    if (!running && !needs_audio()) {
        running = 1;
        origin = now - time_ms() * 48;
        if (active && !paused && pcm_pause(0) < 0)
            stop13(EIO);
    }
    position();
    if (pending && pending_time <= now) {
        pending = 0;
        if (hidden) {
            ++unseen;
            ++skipped;
        } else if (now >= pending_time + TPF && next_frame < total) {
            ++skipped;
        } else if (!headless) {
            draw13();
            position();
            last_av = (now - pending_time) / 48;
            long time = time_ms();
            if (!sent++)
                first_av = last_av;
            if (last_av > worst_av)
                worst_av = last_av;
            if (last_send && time - last_send > worst_gap)
                worst_gap = time - last_send;
            last_send = time;
        }
    } else if (repaint)
        draw13();
    if (running && !paused && !pending && next_frame == total &&
        (active ? audio_eof && !pcm.queued : now >= total * TPF)) {
        ended = repaint = 1;
        now = total * TPF;
        done_sound();
        draw13();
        report13(3);
    }
}

// Separate tiny status surface while indexing or reporting an error.
// The last GUI 22 pointer never points into the codec arena on reuse.
static U small[240 * 60];
static int requested_w, requested_h;
static void status_surface(void) {
    W = min(requested_w, 240);
    H = min(requested_h, 60);
    canvas = small;
}
static void display_size(void) {
    if (!requested_w)
        return;
    if (!surface(requested_w, requested_h) &&
        !surface(min(480, requested_w), min(270, requested_h)) &&
        !surface(min(240, requested_w), min(135, requested_h)))
        stop13(ENOMEM);
}
static void window_event(Event e) {
    if (e.t == CLOSE)
        stop13(0);
    if (e.t == SIZE) {
        theme(e.c);
        requested_w = e.a;
        requested_h = e.b;
        if (arena)
            display_size();
        else
            status_surface();
        repaint = 1;
    }
    if (e.t == PAINT || e.t == OVERFLOW)
        repaint = 1;
    if (e.t == VISIBILITY) {
        int changed = hidden != !e.a;
        hidden = !e.a;
        repaint = 1;
        last_send = 0;
        if (changed && started_at)
            report13(hidden ? 8 : 9);
    }
}
static void input13(Event e) {
    window_event(e);
    if (e.t == VISIBILITY && stop_hidden && !ended && !ask &&
        ((hidden && !paused) || (!hidden && background_pause))) {
        background_pause = hidden;
        e = (Event){.t = KEY, .a = 57};
    }
    if (e.t != KEY)
        return;
    position();
    int space = e.a == 57 || e.b == ' ';
    if (ask) {
        if (space) {
            ask = 0;
            paused = 0;
            reset_play(now / TPF);
            report13(1);
        }
    } else if (e.a == 71 || e.a == 75 || e.a == 77 || (space && ended)) {
        if (ended && audio && (ask = open_sound())) {
            now = 0;
            report13(ask == EBUSY ? 11 : 10);
            ended = 0;
            repaint = 1;
            return;
        }
        long target = now / TPF + (e.a == 75 ? -120 : 120);
        reset_play(e.a == 71 || space ? 0 : target);
        ++seeks;
        report13(6);
    } else if (space) {
        if (running && active && pcm_pause(!paused) < 0)
            stop13(EIO);
        if (paused)
            origin = now - time_ms() * 48;
        last_send = 0;
        progress_ms = time_ms();
        paused = !paused;
        repaint = 1;
        report13(paused ? 4 : 5);
    } else if (e.a == 48 || e.b == 'b' || e.b == 'B') {
        stop_hidden = !stop_hidden;
        repaint = 1;
    } else if (e.a == 72 || e.a == 80 || e.a == 50 || e.b == 'm' || e.b == 'M') {
        if (e.a == 72 || e.a == 80) {
            muted = 0;
            volume = clamp(volume + (e.a == 72 ? 10 : -10), 0, 100);
        } else
            muted = !muted;
        if (active && pcm_volume(muted ? 0 : volume) < 0)
            stop13(EIO);
        repaint = 1;
        report13(7);
    }
}
static void loading13(int percent) {
    if (headless)
        return;
    Event e;
    while (gui(21, 0, &e, 0, 0) == 0) {
        window_event(e);
        if (e.t == KEY && e.a == 57)
            paused = !paused;
    }
    if (!hidden && W && (repaint || time_ms() >= poll_at)) {
        fill(0, 0, W, H, t.bg);
        txt(12, H / 2 - 22, "Проверка MPEG-1", t.text);
        fill(12, H / 2 + 6, (W - 24) * percent / 100, 3, t.accent);
        publish(0, 0, W, H);
        repaint = 0;
        poll_at = time_ms() + 250;
    }
}
static void run13(const char *path, int silent) {
    if (!headless && title("Видео · Пробел / M / Alt+Enter") < 0)
        stop13(ENOMEM);
    inspect(path);
    allocate13();
    display_size();
    if (audio_size && !silent) {
        ask = open_sound();
        if (ask && headless)
            stop13(ask);
    }
    if (!ask)
        reset_play(0);
    else
        repaint = 1;
    started_at = time_ms();
    poll_at = started_at + 2000;
    report13(!ask ? 1 : ask == EBUSY ? 11 : 10);
    for (;;) {
        if (retry)
            send_report();
        if (headless || W || hidden)
            step13();
        if (ended && headless) {
            while (retry) {
                sleep_ms(50);
                send_report();
            }
            return;
        }
        if (time_ms() >= poll_at && running && !ended && !paused && !retry &&
            total * TPF - now > 24000) {
            report13(2);
            poll_at = time_ms() + 2000;
        }
        int idle = (!headless && !W && !hidden) || ended || ask || (paused && running && frame && next_frame * TPF > base);
        uint64_t deadline = idle && !retry ? INT64_MAX : time_ms() + (idle ? 50 : 10);
        if (!idle && (!running || (!pending && next_frame < total) || needs_audio()))
            deadline = 0;
        if (headless) {
            if (deadline)
                sleep_ms(10);
        } else {
            Event e;
            int r = gui(21, 0, &e, 0, deadline);
            if (!r)
                input13(e);
            else if (r != -EAGAIN)
                stop13(EIO);
        }
    }
}

static int finish13(void) {
    done_sound();
    if (input_fd >= 0)
        close(input_fd);
    if (!ended)
        report13(error13 ? 12 : 13);
    if (headless || !error13)
        return error13;
    // No codec/PCM reservations in an error window. The canvas is the
    // heap tail; release it before the arena, then request just the UI.
    status_surface();
    if (W) {
        fill(0, 0, W, H, t.panel);
        publish(0, 0, W, H);
    }
    if (arena)
        pages(-allocated - (long)(capacity / 4096));
    if (title("Видео · ошибка") < 0)
        return error13;
    for (;;) {
        if (retry)
            send_report();
        if (W && !hidden) {
            fill(0, 0, W, H, t.panel);
            txt(10, H / 2 - 22, error13 == ENOMEM ? "Недостаточно памяти" :
                error13 == EIO ? "Ошибка чтения или PCM" :
                error13 == ENOEXEC ? "Формат не поддержан" : "Повреждённый поток", t.warn);
            txt(10, H / 2 + 4, "MPEG-1 24 fps · MP2 48 kHz", t.text);
            publish(0, 0, W, H);
        }
        Event e;
        if (gui(21, 0, &e, 0, retry ? time_ms() + 50 : INT64_MAX) < 0 || e.t == CLOSE)
            return 0;
        if (e.t == SIZE) {
            theme(e.c);
            requested_w = e.a;
            requested_h = e.b;
            status_surface();
        }
        if (e.t == VISIBILITY)
            hidden = !e.a;
    }
}
static int launch13(int argc, char **argv) {
    if (argc != 2 && !(argc == 3 && (eq(argv[1], "-test") || eq(argv[1], "-silent"))))
        return fail("usage: play [-test|-silent] /movie.mpg\n");
    const char *path = argv[argc - 1];
    char absolute[511] = {0};
    if (*path != '/') {
        int n = getcwd(absolute, sizeof absolute - 1);
        if (n <= 0 || n >= (int)sizeof absolute - 2)
            return fail("play: path too long\n");
        if (absolute[n - 1] != '/')
            absolute[n++] = '/';
        if (!copystr(absolute + n, path, sizeof absolute - n))
            return fail("play: path too long\n");
        path = absolute;
    }
    if (len(path) > 510) return fail("play: path too long\n");
    if (argc == 2) {
        char req[512] = "+";
        if (!copystr(req + 1, path, sizeof req - 1))
            return fail("play: path too long\n");
        int r = gui(25, 0, req, len(req), 0);
        return r < 0 ? fail("play: use the focused GUI terminal or play -test FILE\n") : 0;
    }
    char args[550] = "/bin/play\0-test";
    if (eq(argv[1], "-silent"))
        copystr(args + 10, "-silent", 8);
    int off = 11 + len(args + 10);
    copystr(args + off, path, 512);
    long child = spawn_limited(args, off + len(path) + 1, CAP_FILE | CAP_NOEXEC | CAP_PCM, path);
    if (child < 0)
        return report(path, child);
    long status = wait(child);
    if (status)
        report(path, -status);
    return status;
}
int app_main(int argc, char **argv, char **env) {
    (void)env;
    if (rights() != (CAP_FILE | CAP_NOEXEC | CAP_PCM))
        return launch13(argc, argv);
    if (argc != 3)
        return EINVAL;
    headless = !eq(argv[1], "-window");
    if (!__builtin_setjmp(unwind))
        run13(argv[2], eq(argv[1], "-silent"));
    return finish13();
}
