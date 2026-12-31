// Small multi-call program. Filters allocate only their own working buffers.
#include "common.h"
#include "ui.h"
static int color;
enum { BLOCK = 8192 };
static int output_error;
static int sendbuf(const void *p, size_t n) {
    int r = write_all(1, p, n);
    if (r < 0)
        output_error = r == -EPIPE ? 141 : report("stdout", r);
    return output_error;
}
static int echo_args(int fd, int argc, char **v, int start) {
    for (int i = start; i < argc; i++) {
        if ((i > start && write_all(fd, " ", 1) < 0) || write_all(fd, v[i], len(v[i])) < 0)
            return fail("write failed\n");
    }
    return write_all(fd, "\n", 1) < 0 ? fail("write failed\n") : 0;
}
static int test(int n, char **v) {
    if (eq(v[0], "[")) {
        if (n < 2 || !eq(v[n - 1], "]"))
            return 2;
        n--;
    }
    if (n == 1)
        return 1;
    if (n == 2)
        return !*v[1];
    if (n == 3) {
        if (eq(v[1], "-z"))
            return !!*v[2];
        if (eq(v[1], "-n"))
            return !*v[2];
        FileInfo st;
        if (stat(v[2], &st) < 0)
            return 1;
        if (eq(v[1], "-e"))
            return 0;
        if (eq(v[1], "-f"))
            return st.directory;
        if (eq(v[1], "-d"))
            return !st.directory;
    }
    if (n == 4) {
        if (eq(v[2], "=") || eq(v[2], "=="))
            return !eq(v[1], v[3]);
        if (eq(v[2], "!="))
            return eq(v[1], v[3]);
        int a = integer(v[1]), b = integer(v[3]);
        if (a < 0 || b < 0)
            return 2;
        if (eq(v[2], "-lt"))
            return a >= b;
        if (eq(v[2], "-gt"))
            return a <= b;
        if (eq(v[2], "-le"))
            return a > b;
        if (eq(v[2], "-ge"))
            return a < b;
        if (eq(v[2], "-eq"))
            return a != b;
        if (eq(v[2], "-ne"))
            return a == b;
    }
    return 2;
}
static int listing(const char *p) {
    FileInfo st;
    int rc = stat(p, &st);
    if (rc < 0)
        return report(p, rc);
    if (!st.directory) {
        print(p);
        print("  ");
        number(st.size);
        print(" B\n");
        return 0;
    }
    for (int i = 0;; i++) {
        char name[57], path[513];
        int n = list(p, i, name, 56);
        if (n <= 0)
            return n < 0 ? report(p, n) : 0;
        name[n] = 0;
        if (!join(path, sizeof path, p, "/") || !join(path, sizeof path, path, name))
            return fail("ls: path too long\n");
        if (stat(path, &st) < 0)
            continue;
        if (sendbuf(name, n))
            return output_error;
        if (st.directory)
            print("/\n");
        else {
            print("  ");
            number(st.size);
            print(" B\n");
        }
    }
}
#include "filters.h"

static int stream(const char *cmd, int fd, int limit, const char *pattern, char option) {
    unsigned char chunk[BLOCK];
    if (pattern || eq(cmd, "tail"))
        return filter(fd, limit, pattern);
    int head = eq(cmd, "head"), wc = eq(cmd, "wc");
    if (head && !limit)
        return 0;
    uint64_t bytes = 0, lines = 0, words = 0;
    int inword = 0;
    for (;;) {
        int n = read(fd, chunk, sizeof chunk);
        if (n < 0)
            return report(cmd, n);
        if (n == 0)
            break;
        if (!head && !wc) {
            if (sendbuf(chunk, n))
                return output_error;
            continue;
        }
        for (int i = 0; i < n; i++) {
            unsigned char b = chunk[i];
            if (wc) {
                int ws = b == ' ' || (b >= 9 && b <= 13);
                words += !ws && !inword;
                inword = !ws;
                lines += b == '\n';
            } else if (head && b == '\n' && !--limit)
                return sendbuf(chunk, i + 1);
        }
        bytes += n;
        if (head && sendbuf(chunk, n))
            return output_error;
    }
    if (wc) {
        if (option == 'l')
            number(lines);
        else if (option == 'c')
            number(bytes);
        else {
            number(lines);
            print(" ");
            number(words);
            print(" ");
            number(bytes);
        }
        print("\n");
    }
    return 0;
}

static int monitor(int top) {
    Info a;
    int page = 0, skip = 0;
    if (top)
        tty(0, 1);
    do {
        info(0, 0, &a);
        if (top) {
            frame("top", color);
            print("  free ");
            number(a.v[1]);
            print(" KiB  tasks ");
            number(a.v[6]);
            print("  CPU user ticks ");
            number(a.v[9]);
            print(" / ");
            number(a.v[8]);
            print("\n");
        }
        print("  PID  PPID  GROUP  STATE   KiB   CPU-ms  NAME\n");
        int id = 0, more = 0;
        for (int i = 0;; i++) {
            if (info(2, id, &a) <= 0)
                break;
            id = a.v[5];
            if (i >= skip) {
                print("  ");
                number(a.v[0]);
                print("    ");
                number(a.v[1]);
                print("    ");
                number(a.v[2]);
                print(a.v[6] == 0 ? "    ready   " : a.v[6] == 1 ? "    wait    " : "    stop    ");
                number(a.v[3]);
                print("   ");
                number(a.v[4]);
                print("   ");
                print(a.name);
                print("\n");
            }
            if (!id)
                break;
            if (top && i >= skip + 17) {
                more = 1;
                break;
            }
        }
        if (!top)
            break;
        footer("q quit | n next | b back | 1 s refresh", color);
        int64_t end = time_ms() + 1000;
        while (time_ms() < end) {
            int k = tty(0, 5);
            if (k == 'q' || k == 'Q' || k == 4) {
                restore();
                return 0;
            }
            if (k == 'n') {
                page = more ? page + 1 : 0;
                break;
            }
            if (k == 'b') {
                if (page)
                    page--;
                break;
            }
            sleep_ms(30);
        }
        skip = page * 18;
    } while (top);
    return 0;
}
static int viewer(int fd) {
    unsigned char chunk[BLOCK];
    uint64_t pos = 0, back[128];
    int depth = 0;
    tty(0, 1);
    for (;;) {
        frame("less", color);
        if (seek(fd, pos, 0) < 0) {
            restore();
            return fail("seek failed\n");
        }
        int n = read(fd, chunk, sizeof chunk);
        if (n < 0) {
            restore();
            return report("less", n);
        }
        int rows = 0, col = 0, i = 0;
        while (i < n && rows < 20) {
            unsigned char b = chunk[i];
            if (b == '\n') {
                rows++;
                col = 0;
            } else if ((b & 192) != 128) {
                if (col == 78) {
                    print("\n");
                    col = 0;
                    if (++rows == 20)
                        break;
                }
                col++;
            }
            if (b != 10 && (b < 32 || b == 127))
                b = '.';
            write(1, &b, 1);
            i++;
        }
        footer("Space/PgDn next | b/PgUp back | Home start | q quit", color);
        int c = readkey();
        if (c == 'q' || c == 4)
            break;
        if (c == HOME_KEY) {
            pos = 0;
            depth = 0;
        }
        if (c == 'b' || c == UP || c == PAGE_UP)
            pos = depth ? back[--depth] : 0;
        if ((c == ' ' || c == DOWN || c == PAGE_DOWN || c == 10) && i) {
            if (depth == 128) {
                for (int j = 1; j < 128; j++)
                    back[j - 1] = back[j];
                depth--;
            }
            back[depth++] = pos;
            pos += i;
        }
    }
    restore();
    return 0;
}
// The displayed RTC is never an implicit trust decision.
static int clock_command(int argc, char **argv) {
    const char *opt = argc > 1 ? argv[1] : "";
    int op = argc == 1 ? 0 : eq(opt, "trust") ? 1 : eq(opt, "revoke") ? 2 : -1;
    uint64_t value = 0;
    if (argc == 3 && eq(opt, "set") && len(argv[2]) == 14) {
        op = 3;
        for (const char *p = argv[2]; *p; ++p) {
            if (*p < '0' || *p > '9')
                return fail("clock: expected UTC YYYYMMDDhhmmss\n");
            value = value * 10 + (*p - '0');
        }
    } else if (argc > 2 || op < 0)
        return fail("clock [trust | revoke | set YYYYMMDDhhmmss]\n");
    long stamp = call(SYS_CLOCK_CTL, op, value, 0, 0, 0);
    if (stamp == -ENODEV)
        return fail("RTC invalid battery status: UTC untrusted\n");
    if (stamp == -EIO)
        return fail("RTC unavailable or invalid date: UTC untrusted\n");
    if (stamp == -EINVAL)
        return fail("clock: invalid UTC date (2000..2099)\n");
    if (stamp < 0)
        return report("clock", stamp);
    if (op == 2) {
        print("UTC untrusted\n");
        return 0;
    }
    char text[] = "0000-00-00 00:00:00 UTC ";
    for (int i = 18; i >= 0; --i) {
        if (text[i] != '0')
            continue;
        text[i] += stamp % 10;
        stamp /= 10;
    }
    long reason = call(SYS_CLOCK_CTL, 4, 0, 0, 0, 0);
    print(reason & 256 ? "RTC + manual correction: " : "RTC: ");
    print(text);
    int trusted = realtime_utc() >= 0;
    print(trusted ? "trusted (this boot)" : "untrusted");
    unsigned char sample[8];
    print(random_bytes(sample, sizeof sample) == sizeof sample ? " | RNG: RDRAND\n"
                                                              : " | RNG: unavailable\n");
    if (!trusted) {
        const char *why[] = {"not confirmed", "revoked", "rollback or clock drift",
                             "RTC error", "manual change; confirmation required"};
        print((reason & 7) < 5 ? why[reason & 7] : "unknown");
        print(". Check UTC independently before running clock trust.\n");
    }
    return op == 1 && !trusted;
}

int app_main(int argc, char **argv, char **env) {
    if (argc < 2)
        return fail("usage: box command [args]\n");
    argc--;
    argv++;
    char *cmd = argv[0], *p = argc > 1 ? argv[1] : ".";
    if (eq(cmd, "clock"))
        return clock_command(argc, argv);
    int screen = tty(1, 0) == 1 && tty(0, 3) > 0;
    color = screen;
    for (int i = 0; env[i]; i++)
        if (starts(env[i], "NO_COLOR=") && env[i][9])
            color = 0;
    if (eq(cmd, "true") || eq(cmd, "export") || eq(cmd, "unset"))
        return 0;
    if (eq(cmd, "false"))
        return 1;
    if (eq(cmd, "[") || eq(cmd, "test"))
        return test(argc, argv);
    if (eq(cmd, "echo"))
        return echo_args(1, argc, argv, 1);
    if (eq(cmd, "ascii")) {
        print("  /\\_/\\\n ( o.o )\n  > ^ <\n");
        return 0;
    }
    if (eq(cmd, "clear")) {
        if (tty(1, 0) == 1)
            print("\033[2J\033[H");
        return 0;
    }
    if (eq(cmd, "env")) {
        for (; *env; env++) {
            print(*env);
            print("\n");
        }
        return 0;
    }
    if (eq(cmd, "sleep")) {
        int n = integer(p);
        if (n < 0 || n > 86400)
            return fail("sleep: 0..86400 seconds\n");
        return n ? sleep_ms(n * 1000) : 0;
    }
    if (eq(cmd, "pwd")) {
        char chunk[513];
        int n = getcwd(chunk, sizeof chunk);
        if (n < 0)
            return report("pwd", n);
        write_all(1, chunk, n);
        print("\n");
        return 0;
    }
    if (eq(cmd, "ls"))
        return listing(p);
    if (eq(cmd, "ps") || eq(cmd, "top"))
        return monitor(eq(cmd, "top") && screen && !eq(p, "-1"));
    if (eq(cmd, "mem") || eq(cmd, "df")) {
        return memory_info(cmd, p);
    }
    if (eq(cmd, "touch") || eq(cmd, "write") || eq(cmd, "append")) {
        if (argc < 2)
            return fail("path required\n");
        int fd = open(p, O_WRITE | O_CREATE |
                             (eq(cmd, "touch")   ? 0
                              : eq(cmd, "write") ? O_TRUNC
                                                 : O_APPEND));
        if (fd < 0)
            return report(p, fd);
        int r = eq(cmd, "touch") ? 0 : echo_args(fd, argc, argv, 2);
        close(fd);
        return r;
    }
    if (eq(cmd, "mkdir") || eq(cmd, "cd") || eq(cmd, "rmdir") || eq(cmd, "rm") || eq(cmd, "mv")) {
        if (argc < 2)
            return fail("path required\n");
        int r = eq(cmd, "mv")   ? (argc == 3 ? rename(p, argv[2]) : -EINVAL)
                : eq(cmd, "rm") ? unlink(p)
                                : directory(p, eq(cmd, "cd")      ? 0
                                               : eq(cmd, "mkdir") ? 1
                                                                  : 2);
        return r < 0 ? report(p, r) : 0;
    }
    int index = 1, limit = 10;
    char option = 0, *pattern = 0;
    if (eq(cmd, "wc") && (eq(p, "-l") || eq(p, "-c"))) {
        option = p[1];
        index++;
    }
    if ((eq(cmd, "head") || eq(cmd, "tail")) && eq(p, "-n")) {
        if (argc < 3 || (limit = integer(argv[2])) < 0)
            return fail("expected -n NUMBER\n");
        index = 3;
    }
    if (eq(cmd, "grep")) {
        if (argc < 2)
            return fail("grep TEXT [FILE]\n");
        pattern = p;
        index++;
    } else if (!eq(cmd, "cat") && !eq(cmd, "wc") && !eq(cmd, "head") && !eq(cmd, "tail") &&
               !eq(cmd, "less") && !eq(cmd, "more"))
        return fail("unknown box command\n");
    if (argc > index + 1)
        return fail("one input file expected\n");
    int fd = index < argc && !eq(argv[index], "-") ? open(argv[index], O_READ) : 0;
    if (fd < 0)
        return report(argv[index], fd);
    if ((eq(cmd, "less") || eq(cmd, "more")) && screen && fd)
        return viewer(fd);
    return stream(cmd, fd, limit, pattern, option);
}
