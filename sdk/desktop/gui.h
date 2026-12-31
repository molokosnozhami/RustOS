// RustOS GUI v1. One private, tightly packed XRGB surface per client.
#pragma once
#include "rustos.h"
#include "font.h"
typedef uint32_t U;
typedef struct {
    int t, a, b, c, d, e, f, g;
} Event;
enum { SIZE = 1, KEY, UPKEY, BUTTON, CLOSE, FOCUS, MOVE, TIMER, OVERFLOW, PAINT, DOWNLOAD_PICKED, VISIBILITY };
enum { SHIFT = 1, CTRL = 2, ALT = 4 };
enum { CW = 8, LH = 20, BAR = 34, GAP = 8, PANEL = 40 };
static inline long gui(int op, int id, const void *ptr, size_t n, uint64_t arg) {
    return call(SYS_GUI, op, id, (uintptr_t)ptr, n, arg);
}
static U *canvas;
static int W, H, allocated;
static inline int min(int a, int b) { return a < b ? a : b; }
static inline int max(int a, int b) { return a > b ? a : b; }
static inline int clamp(int x, int a, int b) { return min(max(x, a), b); }
static inline int surface(int w, int h) {
    if (w < 1 || h < 1 || w > 1024 || h > 768)
        return 0;
    int need = (w * h + 1023) / 1024;
    if (allocated != need) {
        long base = pages(need - allocated);
        if (base < 0)
            return 0;
        if (!allocated)
            canvas = (U *)base;
        allocated = need;
    }
    W = w;
    H = h;
    return 1;
}
static inline int title(const char *s) { return gui(20, 0, s, len(s), 1); }
static inline int publish(int x, int y, int w, int h) {
    Event r = {x, y, w, h, W, H, 0, 0};
    return gui(22, 0, &r, 0, (uintptr_t)canvas);
}
typedef struct {
    U desk, panel, bg, bar, line, text, dim, accent, sel, ink, warn, term;
} Theme;
static Theme t;
static inline void theme(int light) {
    t = light ? (Theme){0xbac8cd, 0xeaf0f2, 0xf9fcfc, 0xeaf0f2, 0xb6c8cf, 0x1d3039,
                        0x486570, 0x006a61, 0xc0ebe1, 0xffffff, 0x9c3d23, 0xf2f7f7}
              : (Theme){0x0b121b, 0x182430, 0x131e2a, 0x1b2a39, 0x304355, 0xe2ebf5,
                        0x96aabe, 0x62e0bd, 0x20463f, 0x0c2825, 0xffac89, 0x0d1722};
}
static inline void fill(int x, int y, int w, int h, U c) {
    if (w <= 0 || h <= 0)
        return;
    int x1 = min((int64_t)x + w > W ? W : x + w, W), y1 = min((int64_t)y + h > H ? H : y + h, H);
    for (int j = max(y, 0); j < y1; j++)
        for (int i = max(0, x); i < x1; i++)
            canvas[j * W + i] = c;
}
static inline void border(int x, int y, int w, int h, U c) {
    if (w <= 0 || h <= 0 || x < -2048 || x > W || y < -2048 || y > H || w > 4096 || h > 4096)
        return;
    fill(x, y, w, 1, c);
    fill(x, y + h - 1, w, 1, c);
    fill(x, y, 1, h, c);
    fill(x + w - 1, y, 1, h, c);
}
static inline void dot(int x, int y, U c) {
    if ((unsigned)x < (U)W && (unsigned)y < (U)H)
        canvas[y * W + x] = c;
}
static inline void line(int x, int y, int u, int v, U c) {
    if (x < -2048 || x > 2048 || y < -2048 || y > 2048 || u < -2048 || u > 2048 || v < -2048 ||
        v > 2048)
        return;
    int a = x < u ? 1 : -1, b = y < v ? 1 : -1, dx = (u - x) * a, dy = (y - v) * b, e = dx + dy;
    for (;;) {
        dot(x, y, c);
        if (x == u && y == v)
            return;
        int n = 2 * e;
        if (n >= dy) {
            e += dy;
            x += a;
        }
        if (n <= dx) {
            e += dx;
            y += b;
        }
    }
}
static inline void blit(int x, int y, int w, int h, int u, int v) {
    if (x < -W || y < -H || u < -W || v < -H || w <= 0 || h <= 0 || x >= W || y >= H || u >= W ||
        v >= H)
        return;
    int a = max(0, max(-x, -u)), b = max(0, max(-y, -v));
    w = min(w, W - max(x, u));
    h = min(h, H - max(y, v));
    for (int j = b; j < h; j++)
        for (int i = a; i < w; i++) {
            int k = u > x ? w - 1 - i + a : i, l = v > y ? h - 1 - j + b : j;
            canvas[(v + l) * W + u + k] = canvas[(y + l) * W + x + k];
        }
}
static inline U blend(U a, U b, int alpha) {
    U x = (a & 0xff00ff) * (16 - alpha) + (b & 0xff00ff) * alpha;
    U y = (a & 0xff00) * (16 - alpha) + (b & 0xff00) * alpha;
    return ((x >> 4) & 0xff00ff) | ((y >> 4) & 0xff00);
}
static inline int glyph_index12(U ch) {
    if (ch >= 32 && ch < 127) return ch - 32;
    if (ch >= 0x410 && ch < 0x450) return ch - 0x410 + 95;
    if (ch == 0x401) return 159;
    if (ch == 0x451) return 160;
    if (ch >= 0x2500 && ch < 0x2580) return ch - 0x2500 + 161;
    if (ch >= 0xa0 && ch < 0x100) return ch - 0xa0 + 289;
    for (U i=0; i<sizeof glyph_more/sizeof *glyph_more; ++i)
        if (ch==glyph_more[i]) return 385+i;
    return '?' - 32;
}
static inline void glyph(int x, int y, U ch, U color) {
    if (x <= -8 || x >= W || y <= -16 || y >= H)
        return;
    int k = glyph_index12(ch);
    for (int j = max(-y, 0); j < min(H - y, 16); j++)
        for (int i = max(-x, 0); i < min(W - x, 8); i++) {
            int a = (glyphs[k][j * 4 + i / 2] >> (4 * (i & 1))) & 15;
            if (a) {
                U *p = &canvas[(y + j) * W + x + i];
                *p = a == 15 ? color : blend(*p, color, a);
            }
        }
}
static inline int encode(U c, char *s) {
    if (c < 128) {
        s[0] = c;
        return 1;
    }
    if (c < 2048) {
        s[0] = 192 | (c >> 6);
        s[1] = 128 | (c & 63);
        return 2;
    }
    if (c < 65536) {
        s[0] = 224 | (c >> 12);
        s[1] = 128 | ((c >> 6) & 63);
        s[2] = 128 | (c & 63);
        return 3;
    }
    s[0] = 240 | (c >> 18);
    s[1] = 128 | ((c >> 12) & 63);
    s[2] = 128 | ((c >> 6) & 63);
    s[3] = 128 | (c & 63);
    return 4;
}
static inline U rune(const char **s) {
    U c = (unsigned char)*(*s)++;
    if (c < 128)
        return c;
    int n = c >= 240 ? 3 : c >= 224 ? 2 : 1;
    c &= 127 >> (n + 1);
    while (n--) {
        if ((**s & 192) != 128)
            return '?';
        c = c * 64 + (*(*s)++ & 63);
    }
    return c;
}
static inline int label(int x, int y, const char *s, int right, U c) {
    while (*s && x + 8 <= right) {
        glyph(x, y, rune(&s), c);
        x += CW;
    }
    return x;
}
static inline int txt(int x, int y, const char *s, U c) { return label(x, y, s, W, c); }
static inline int width(const char *s) {
    int n = 0;
    while (*s) {
        rune(&s);
        n += 8;
    }
    return n;
}
static inline char *dec(char *end, uint64_t x) {
    *--end = 0;
    do {
        *--end = '0' + x % 10;
        x /= 10;
    } while (x);
    return end;
}
static inline int num(int x, int y, uint64_t v, U c) {
    char b[24];
    return txt(x, y, dec(b + 24, v), c);
}
static inline int copystr(char *d, const char *s, int cap) {
    int i = 0;
    while (i + 1 < cap && s[i]) {
        d[i] = s[i];
        i++;
    }
    d[i] = 0;
    return !s[i];
}
enum { FILES, EDIT, TERM, TASKS, SETTINGS, WEB, DEMO, HANG, RECOVER, VIEWER, PLAYER };
static const char *const names[] = {"Файлы",     "Редактор", "Терминал", "Процессы",
                                    "Настройки", "Браузер",     "Пиксели",  "Стресс", "Восстановление", "Чтение", "Видео"};
static inline void icon(int x, int y, int type, U c) {
    switch (type) {
    case FILES:
        fill(x, y + 3, 6, 3, c);
        border(x, y + 5, 15, 10, c);
        fill(x + 2, y + 7, 11, 6, c);
        break;
    case EDIT:
        border(x + 2, y + 1, 12, 15, c);
        for (int i = 4; i < 12; i += 3)
            fill(x + 5, y + i, i == 10 ? 4 : 6, 1, c);
        break;
    case TERM:
        line(x + 1, y + 3, x + 6, y + 8, c);
        line(x + 1, y + 13, x + 6, y + 8, c);
        fill(x + 8, y + 12, 7, 2, c);
        break;
    case TASKS:
        for (int i = 0; i < 4; i++) {
            int h = (int[]){6, 12, 8, 15}[i];
            fill(x + 4 * i, y + 15 - h, 2, h, c);
        }
        break;
    case SETTINGS:
        for (int i = 0; i < 3; i++) {
            fill(x, y + 3 + i * 5, 15, 1, c);
            fill(x + (i == 1 ? 10 : 3), y + 2 + i * 5, 3, 3, c);
        }
        break;
    case PLAYER:
        border(x, y + 1, 16, 14, c);
        for (int i = 0; i < 5; i++)
            fill(x + i + 6, y + 4 + i, 1, 9 - i * 2, c);
        break;
    case WEB:
        border(x + 1, y + 2, 14, 12, c);
        fill(x + 2, y + 5, 12, 1, c);
        fill(x + 4, y + 8, 8, 2, c);
        break;
    default:
        for (int i = 0; i < 4; i++)
            fill(x + i % 2 * 8, y + i / 2 * 8, 6, 6, c);
    }
}
static inline void button(int x, int y, int w, const char *s, int hot) {
    fill(x, y, w, 24, hot ? t.accent : t.bar);
    if (!hot)
        border(x, y, w, 24, t.line);
    label(x + max(5, (w - width(s)) / 2), y + 4, s, x + w - 2, hot ? t.ink : t.text);
}
static inline void scroll(int top, int rows, int count, int y, int h) {
    if (count <= rows || h < 16)
        return;
    int a = max(12, rows * h / count);
    fill(W - 6, y, 3, h, t.line);
    fill(W - 6, y + (int64_t)(h - a) * clamp(top, 0, count - rows) / (count - rows), 3, a, t.dim);
}
static inline void field(int x, int y, int w, const char *s) {
    fill(x, y, w, 27, t.term);
    border(x, y, w, 27, t.accent);
    int n = width(s);
    while (*s && n > w - 20) {
        rune(&s);
        n -= 8;
    }
    fill(txt(x + 8, y + 5, s, t.text), y + 6, 1, 15, t.accent);
}
