#include "common.h"
#include "sh/expand.h"
#include "sh/jobs.h"
#include "sh/execute.h"
#include "sh/line.h"
static int history_snapshot(int n) {
    for (int i = 0; i < hcount; i++)
        n = pack(packed, n, sizeof packed, entry(i));
    return n;
}
static int show_help(int n, char **v) {
    if (n > 1 && eq(v[1], "linux")) {
        print("linux [--trace] PROGRAM [ARG ...]  static x86-64 Linux ELF\n");
        return 0;
    }
    if (n == 1) {
        print("RustOS sh | help NAME | simple: rescue | F2: EN/RU | Ctrl-R: find\n"
              "files   pwd cd ls mkdir touch cat cp mv rm rmdir df edit recover\n"
              "text    echo write append head tail wc grep less count copy\n"
              "network net status/stats/dhcp/static   resolve ping fetch\n"
              "system  mem ps top clock cpu hw usb install disk memtest reboot clear ascii color\n"
              "jobs    jobs fg bg wait kill stop cont sleep | Ctrl-C Ctrl-Z\n"
              "shell   history export unset env sh test if for while exit linux\n"
              "syntax  ; && || & | < > >> 2> 2>> 2>&1    history off / -c\n");
        return 0;
    }
    const char *names[] = {
        "cd",      "pwd",    "ls",    "mkdir",  "touch",   "rm",     "rmdir", "mv",   "cp",
        "copy",    "cat",    "df",    "mem",    "ps",      "top",    "head",  "tail", "wc",
        "grep",    "less",   "more",  "edit",   "history", "sh",     "sleep", "echo", "write",
        "append",  "export", "unset", "color",  "count",   "hello",  "jobs",  "fg",   "bg",
        "wait",    "kill",   "clear", "env",    "test",    "simple", "stop",  "cont", "disk",
        "memtest", "ascii",  "exit", "clock", "reboot", "net","resolve","ping","fetch","recover","cpu","hw","usb","install",0};
    const char *usage[] = {"[DIR]  change directory",
                           "  current directory",
                           "[DIR]  list entries",
                           "DIR",
                           "FILE",
                           "FILE",
                           "DIR",
                           "SRC DEST",
                           "SRC DEST  atomic replacement",
                           "SRC DEST",
                           "[FILE]  stream bytes",
                           "  disk space",
                           "[-v]  guest RAM",
                           "  list processes",
                           "[-1]  q quits",
                           "[-n N] [FILE]",
                           "[-n N] [FILE]  last N lines, streamed",
                           "[-l|-c] [FILE]",
                           "TEXT [FILE]  literal, streamed",
                           "[FILE]  Space next, b back, q quit",
                           "[FILE]",
                           "FILE  :n :b :/ TEXT :wq :q!",
                           "[-c|off|on]  leading space skips history",
                           "FILE [ARGS...]",
                           "SECONDS",
                           "[TEXT...]",
                           "FILE TEXT",
                           "FILE TEXT",
                           "NAME[=value]",
                           "NAME",
                           "on|off",
                           "[FILE]  count bytes and lines",
                           "[ARGS...]",
                           "  show groups",
                           "[ID]",
                           "[ID]",
                           "[ID]",
                           "[-9|-STOP|-CONT] ID",
                           "  clear terminal",
                           "  exported variables",
                           "A = B | -e FILE | -d DIR",
                           "  rescue shell; shell returns",
                           "ID",
                           "ID",
                           "  controller",
                           "  check allocator",
                           "  mascot",
                           "[STATUS]",
                           "[trust | revoke | set YYYYMMDDhhmmss]  check UTC before trusting this boot",
                           "  restart","status | stats | dhcp | static 10.0.2.15/24 10.0.2.2 10.0.2.3",
                           "NAME","[-c COUNT] [-W MS] HOST","[-o FILE] http://HOST[:PORT]/path",
                           "list | view ID [offset] | copy ID NEW | drop ID yes","  CPU slices and ticks","[full] hardware report","ls PATH | check PATH | cat PATH | get PATH NEW | rescan","[plan PORT | apply PORT CODE | cancel | confirm | rollback]"};
    _Static_assert(sizeof names == sizeof usage + sizeof(char *), "usage mismatch");
    for (int i = 0; names[i]; i++)
        if (eq(v[1], names[i])) {
            print(names[i]);
            print(" ");
            print(usage[i]);
            print("\n");
            return 0;
        }
    return fail("help: unknown command\n");
}

static char unit[LINE_CAP + 1], chunk[4096];
static int unitlen;
static int syntax(const char *file, int first, const char *reason) {
    int col = 1;
    for (int i = 0; i < where && i < unitlen; i++) {
        if (unit[i] == '\n') {
            first++;
            col = 1;
        } else if ((unit[i] & 192) != 128)
            col++;
    }
    char s[32];
    err(file);
    err(":");
    decimal(s, first);
    err(s);
    err(":");
    decimal(s, col);
    err(s);
    err(": syntax: ");
    err(reason);
    err("\n");
    return 2;
}
static int feed(const char *file, int first, int run) {
    int back = 0;
    while (back < unitlen && unit[unitlen - 1 - back] == '\\')
        back++;
    if (back & 1) {
        unitlen--;
        return 0;
    }
    unit[unitlen] = 0;
    int r = parse(unit);
    if (r < 0)
        return syntax(file, first, why);
    if (!r) {
        if (unitlen == LINE_CAP)
            return syntax(file, first, "block too long");
        unit[unitlen++] = '\n';
        return 0;
    }
    if (run) {
        used = 0;
        execute(0, nt);
    }
    unitlen = 0;
    return 1;
}
static int script(int fd, const char *name, int run) {
    int number = 1, more = 0;
    unitlen = 0;
    startline = 1;
    while (!flow) {
        int n = read(fd, chunk, sizeof chunk);
        if (n < 0)
            return report(name, n);
        if (!n)
            break;
        for (int i = 0; i < n && !flow; i++) {
            char b = chunk[i];
            where = unitlen;
            if (!b)
                return syntax(name, startline, "NUL in script");
            if (b != '\n') {
                if (unitlen == LINE_CAP)
                    return syntax(name, startline, "block too long");
                unit[unitlen++] = b;
                continue;
            }
            int r = feed(name, startline, run);
            if (r == 2)
                return r;
            more = !r;
            number++;
            if (!more)
                startline = number;
        }
    }
    if (unitlen && !flow) {
        int r = feed(name, startline, run);
        if (r == 2)
            return r;
        more = !r;
    }
    if (more && !flow) {
        where = unitlen;
        return syntax(name, startline, "unfinished block");
    }
    return 0;
}
int app_main(int argc, char **argv, char **env) {
    if (argc >= 3 && eq(argv[1], "--snapshot")) {
        if (eq(argv[2], "jobs"))
            return print_snapshot();
        if (eq(argv[2], "help"))
            return show_help(argc - 2, argv + 2);
        for (int i = 3; i < argc; i++) {
            if (eq(argv[2], "history")) {
                number(i - 2);
                print("  ");
            }
            if (write_all(1, argv[i], len(argv[i])) < 0 || write_all(1, "\n", 1) < 0)
                return 141;
        }
        return 0;
    }
    self = pid();
    getdir();
    for (; *env; env++)
        binding(*env, 1);
    if (argc == 1 && variable("HOME", 0) < 0)
        assign("HOME", "/", 1);
    assign("PWD", cwd, 1);
    color = !*lookup("NO_COLOR");
    interactive = argc == 1;
    argc_ = argc - !interactive;
    argv_ = argv + !interactive;
    if (!interactive) {
        int fd = open(argv_[0], O_READ);
        if (fd < 0)
            return report(argv_[0], fd);
        int rc = script(fd, argv_[0], 0);
        if (!rc) {
            if (seek(fd, 0, 0) < 0)
                return 1;
            rc = script(fd, argv_[0], 1);
        }
        close(fd);
        wait_all();
        return rc ? rc : status;
    }
    if (!reserve(0) || tty(0, 1) < 0)
        return 1;
    print("Shell release " ROS_RELEASE "\n");
    print("RustOS /bin/sh | help | F2 EN/RU | simple: rescue\n");
    int more = 0;
    while (!flow) {
        poll_jobs(1);
        int n = read_line(more ? "...> " : "rustos$ ");
        if (n == -1) {
            if (!njobs)
                break;
            fail("finish jobs first\n");
            continue;
        }
        if (n < 0) {
            unitlen = more = 0;
            status = 130;
            continue;
        }
        if (n + unitlen > LINE_CAP) {
            fail("block limit exceeded\n");
            unitlen = more = 0;
            status = 2;
            continue;
        }
        remember(line);
        for (int i = 0; i < n; i++)
            unit[unitlen++] = line[i];
        int r = feed("sh", 1, 1);
        if (r == 2) {
            unitlen = 0;
            status = 2;
        }
        more = !r;
    }
    return status;
}
