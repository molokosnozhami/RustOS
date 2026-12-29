#pragma once
#include "../ui.h"
static char hist[32768], draft[LINE_CAP + 1];
static int hsize, hcount, record = 1, ru, rows, col;
static char *entry(int i) {
    char *p = hist;
    while (i-- > 0)
        p += len(p) + 1;
    return p;
}
static void remember(const char *s) {
    int n = len(s) + 1;
    if (!record || n == 1 || space(*s) || n > (int)sizeof hist)
        return;
    if (hcount && eq(entry(hcount - 1), s))
        return;
    while (hcount >= 64 || hsize + n > (int)sizeof hist) {
        int cut = len(hist) + 1;
        hsize -= cut;
        hcount--;
        for (int i = 0; i < hsize; i++)
            hist[i] = hist[i + cut];
    }
    join(hist + hsize, n, s, "");
    hsize += n;
    hcount++;
}
static int history_cmd(int n, char **v) {
    if (n == 1) {
        for (int i = 0; i < hcount; i++) {
            number(i + 1);
            print("  ");
            print(entry(i));
            print("\n");
        }
    } else if (eq(v[1], "-c") || eq(v[1], "clear")) {
        hsize = hcount = 0;
    } else if (eq(v[1], "off") || eq(v[1], "on"))
        record = eq(v[1], "on");
    else
        return fail("history [off|on|-c]\n");
    return 0;
}
static int prevchar(int p) {
    if (p > 0)
        p--;
    while (p > 0 && (line[p] & 192) == 128)
        p--;
    return p;
}
static int after(int p) { return nextchar(line + p) - line; }
static int columns(int a, int b) {
    int n = 0;
    for (int i = a; i < b; i++)
        n += (line[i] & 192) != 128;
    return n;
}
static void remove_text(int a, int b, int *size) {
    *size -= b - a;
    for (int i = a; i <= *size; i++)
        line[i] = line[i + b - a];
}
static int insert(const char *s, int n, int *pos, int *size) {
    if (!reserve(*size + n))
        return 0;
    for (int i = *size; i >= *pos; i--)
        line[i + n] = line[i];
    for (int i = 0; i < n; i++)
        line[*pos + i] = s[i];
    *pos += n;
    *size += n;
    return 1;
}
static void reset_line(void) {
    print("\r");
    move_by(rows, 'A');
    print("\033[J");
    rows = 0;
}
static int term_width(void){
    int w=tty(0,3);
    return w>0 && (w&65535)>0 ? w&65535 : 80;
}
static void paint(const char *prompt, int pos, int size) {
    reset_line();
    int a = 0, b = 0, w = len(prompt) + (ru ? 5 : 0);
    int left = columns(0, pos);
    // Keep a movable window when the command is taller than the screen.
    if (left > 640) {
        int skip = left - 480;
        while (skip--)
            a = after(a);
    }
    b = a;
    for (int i = 0; i < 800 && b < size; i++)
        b = after(b);
    if (ru)
        print("[RU] ");
    print(prompt);
    write_all(1, line + a, b - a);
    int here = w + columns(a, pos), last = w + columns(a, b);
    print(" \r");
    int cols=term_width();
    rows = here / cols;
    col = here % cols;
    move_by(last / cols - rows, 'A');
    move_by(col, 'C');
}
static int has(const char *s, const char *prefix) {
    for (; *s; s++)
        if (starts(s, prefix))
            return 1;
    return !*prefix;
}
static int reverse(int pos, int size) {
    char query[128] = {0};
    int n = 0, k = hcount - 1;
    for (;;) {
        while (k >= 0 && !has(entry(k), query))
            k--;
        reset_line();
        print("search: ");
        print(query);
        print(" | ");
        if (k >= 0) {
            char *h = entry(k);
            int m = 0;
            while (h[m] && m < 48)
                m++;
            while (m > 0 && (h[m] & 192) == 128)
                m--;
            write_all(1, h, m);
        }
        int c = readkey();
        if (c == 18) {
            k--;
            continue;
        }
        if (c == 10 || c == 13 || c == RIGHT || c == 5)
            return k;
        if (c == 3 || c == 7 || c == 0 || c < 0)
            return -1;
        if (c == 8 || c == 127) {
            if (n) {
                do {
                    n--;
                } while (n && (query[n] & 192) == 128);
            }
        } else if (c >= 32 && c < 256 && n < 125)
            query[n++] = c;
        query[n] = 0;
        k = hcount - 1;
        (void)pos;
        (void)size;
    }
}
typedef struct {
    int count, show, more, cut;
    char prefix[513], shared[80];
} Choice;
static void offer(Choice *ch, const char *name, int dir) {
    if (!starts(name, ch->prefix))
        return;
    if (!ch->count) {
        join(ch->shared, sizeof ch->shared, name, "");
        ch->cut = dir;
    } else {
        int i = 0;
        while (ch->shared[i] && ch->shared[i] == name[i])
            i++;
        while (i && (ch->shared[i] & 192) == 128)
            i--;
        ch->shared[i] = 0;
    }
    if (ch->show && ch->more) {
        if (ch->count && ch->count % 18 == 0) {
            print("-- more: Space / q --");
            int key = readkey();
            print("\r\033[K");
            if (key == 'q' || key == 3) {
                ch->more = 0;
                return;
            }
        }
        print(name);
        print(dir ? "/\n" : "\n");
    }
    ch->count++;
}
static int complete(int *pos, int *size, int show) {
    int start = 0, quote = 0, command = 1;
    for (int i = 0; i < *pos; i++) {
        char c = line[i];
        if (!quote && (space(c) || opchar(c))) {
            if (c == '|' || c == ';' || c == '&')
                command = 1;
            else if (start < i)
                command = 0;
            start = i + 1;
        } else if (c == '\\' && i + 1 < *pos)
            i++;
        else if (c == quote)
            quote = 0;
        else if (!quote && (c == '"' || c == '\'')) {
            quote = c;
            if (i == start)
                start++;
        }
    }
    int cut = start;
    for (int i = start; i < *pos; i++)
        if (line[i] == '/')
            cut = i + 1;
    if (*pos - start > 512)
        return 1;
    Choice ch = {.show = show, .more = 1};
    for (int i = cut; i < *pos; i++)
        ch.prefix[i - cut] = line[i];
    if (show) {
        reset_line();
        print("\n");
    }
    char dir[513] = {0};
    if (cut > start) {
        for (int i = start; i < cut; i++)
            dir[i - start] = line[i];
    } else if (command) {
        for (int i = 0; locals[i]; i++)
            offer(&ch, locals[i], 0);
        for (int i = 0; tools[i]; i++)
            offer(&ch, tools[i], 0);
        offer(&ch, "cp", 0);
        join(dir, sizeof dir, "/bin/", "");
    }
    for (int i = 0;; i++) {
        char name[57], path[513];
        FileInfo st;
        int n = list(*dir ? dir : ".", i, name, 56);
        if (n <= 0)
            break;
        name[n] = 0;
        if (!starts(name, ch.prefix) || !join(path, sizeof path, dir, name))
            continue;
        offer(&ch, name, stat(path, &st) == 0 && st.directory);
    }
    if (!ch.count)
        return 1;
    const char *suffix = ch.shared + len(ch.prefix);
    if (!insert(suffix, len(suffix), pos, size))
        return 0;
    if (ch.count == 1 && ch.cut)
        return insert("/", 1, pos, size);
    if (ch.count == 1 && !quote && *pos == *size)
        return insert(" ", 1, pos, size);
    return 1;
}
// -1 EOF, -2 cancel/discard, otherwise a complete UTF-8 byte count.
static int read_line(const char *prompt) {
    int size = 0, pos = 0, index = hcount, tab = 0, bad = 0;
    rows = 0;
    col = len(prompt) + (ru ? 5 : 0);
    line[0] = 0;
    if (ru)
        print("[RU] ");
    print(prompt);
    for (;;) {
        int c = readkey();
        if (c == -EINTR) {
            reset_line();
            poll_jobs(1);
            paint(prompt, pos, size);
            continue;
        }
        if (c == 10 || c == 13) {
            if (pos != size)
                paint(prompt, size, size);
            print("\n");
            if (bad) {
                fail("input rejected: invalid UTF-8, overflow or 16384 byte limit\n");
                return -2;
            }
            return size;
        }
        if (c == 3) {
            print("^C\n");
            return -2;
        }
        if (c < 0) {
            bad = 1;
            continue;
        }
        if (bad)
            continue;
        if (c == 4 && !size) {
            print("\n");
            return -1;
        }
        if (c == UP || c == DOWN || c == 18) {
            if (index == hcount)
                join(draft, sizeof draft, line, "");
            if (c == UP && index)
                index--;
            if (c == DOWN && index < hcount)
                index++;
            if (c == 18) {
                int hit = reverse(pos, size);
                if (hit >= 0)
                    index = hit;
            }
            const char *s = index == hcount ? draft : entry(index);
            if (!reserve(len(s))) {
                bad = 1;
                continue;
            }
            join(line, allocated, s, "");
            pos = size = len(line);
        } else if (c == LEFT)
            pos = prevchar(pos);
        else if (c == RIGHT && pos < size)
            pos = after(pos);
        else if (c == 1 || c == HOME_KEY)
            pos = 0;
        else if (c == 5 || c == END_KEY)
            pos = size;
        else if (c == 21) {
            remove_text(0, pos, &size);
            pos = 0;
        } else if (c == 11)
            remove_text(pos, size, &size);
        else if (c == 12) {
            print("\033[2J\033[H");
            rows = 0;
        } else if (c == 8 || c == 127) {
            int p = prevchar(pos);
            int last = pos == size && pos > 0 && !rows;
            remove_text(p, pos, &size);
            pos = p;
            if (last) {
                col--;
                print("\b \b");
                tab = 0;
                continue;
            }
        } else if (c == DELETE_KEY || c == 4) {
            if (pos < size)
                remove_text(pos, after(pos), &size);
        } else if (c == PREV_WORD || c == 23) {
            int p = pos;
            while (p && space(line[p - 1]))
                p--;
            while (p && !space(line[p - 1]))
                p = prevchar(p);
            if (c == 23)
                remove_text(p, pos, &size);
            pos = p;
        } else if (c == NEXT_WORD) {
            while (pos < size && space(line[pos]))
                pos++;
            while (pos < size && !space(line[pos]))
                pos = after(pos);
        } else if (c == 9) {
            if (!complete(&pos, &size, tab))
                bad = 1;
        } else if (c == RUS || c == ENG) {
            ru = c == RUS;
        } else if (c >= 32 && c < 256) {
            unsigned char b[4] = {(unsigned char)c};
            int n = c < 128 ? 1 : c < 194 ? 0 : c < 224 ? 2 : c < 240 ? 3 : c <= 244 ? 4 : 0;
            for (int i = 1; i < n; i++) {
                int k = readkey();
                if (k < 128 || k >= 192) {
                    bad = 1;
                    break;
                }
                b[i] = k;
            }
            if (!n || (c == 224 && b[1] < 160) || (c == 237 && b[1] >= 160) ||
                (c == 240 && b[1] < 144) || (c == 244 && b[1] >= 144))
                bad = 1;
            if (!bad && !insert((char *)b, n, &pos, &size))
                bad = 1;
            if (!bad && pos == size && rows < 18) {
                // Force the pending auto-wrap before a cursor movement.
                write_all(1, b, n);
                if (++col >= term_width()) {
                    print(" \r");
                    rows++;
                    col = 0;
                }
                tab = 0;
                continue;
            }
        }
        tab = c == 9;
        if (!bad)
            paint(prompt, pos, size);
    }
}
