#pragma once
typedef struct {
    int kind;
    char *path;
} Redir;
typedef struct {
    int n, nr;
    char *args[ARGC];
    Redir redir[NREDIR];
} Stage;
static Stage stages[NSTAGE];
static int history_cmd(int, char **);
static int history_snapshot(int n);
static int show_help(int, char **);
static int color = 1;
static int startline = 1;
static void context(int at) {
    if (interactive)
        return;
    int number = startline;
    for (int i = 0; i < tok[at].off; i++)
        number += src[i] == '\n';
    char n[32];
    decimal(n, number);
    err(argv_[0]);
    err(":");
    err(n);
    err(": ");
}
static const char *tools[] = {
    "echo", "ls",    "pwd",   "mkdir", "touch", "cat",   "mv",     "rm",   "rmdir", "df",
    "mem",  "ps",    "top",   "head",  "tail",  "wc",    "grep",   "less", "more",  "sleep",
    "true", "false", "clear", "ascii", "env",   "write", "append", "test", "[", "clock", 0};
static const char *locals[] = {"cd",   "export",  "unset",  "history", "jobs",     "fg",
                               "bg",   "stop",    "cont",   "wait",    "kill",     "help",
                               "exit", "simple",  "color",  "break",   "continue", "edit",
                               "disk", "memtest", "reboot", "recover", "cpu", "hw", "usb","install", 0};
static int inwords(const char *s, const char **arr) {
    for (int i = 0; arr[i]; i++)
        if (eq(s, arr[i]))
            return 1;
    return 0;
}
static void getdir(void) {
    int n = getcwd(cwd, sizeof cwd - 1);
    cwd[n < 0 ? 0 : n] = 0;
}
static char *equal(char *s) {
    if (!letter(*s))
        return 0;
    while (letter(*s) || digit(*s))
        s++;
    return *s == '=' ? s : 0;
}
static int binding(char *s, int ex) {
    char *val = equal(s);
    if (val)
        *val++ = 0;
    int r = assign(s, val, ex);
    if (val)
        val[-1] = '=';
    return r;
}
static int local(int n, char **v) {
    char *cmd = v[0];
    if (equal(cmd))
        return n == 1 ? binding(cmd, 0) : fail("assignment must stand alone\n");
    if (eq(cmd, "cd")) {
        char *p = n == 1 ? lookup("HOME") : v[1];
        int rc = directory(p, 0);
        if (rc < 0)
            return report(p, rc);
        getdir();
        return 0;
    }
    if (eq(cmd, "export") || eq(cmd, "unset")) {
        for (int i = 1; i < n; i++) {
            if (cmd[0] == 'e') {
                if (binding(v[i], 1))
                    return 1;
            } else {
                int k = variable(v[i], 0);
                if (k >= 0)
                    vars[k] = (Variable){0};
            }
        }
        return 0;
    }
    if (eq(cmd, "exit") || eq(cmd, "simple")) {
        if (interactive && njobs)
            return fail("finish jobs first\n");
        flow = EXIT;
        return n > 1 ? integer(v[1]) & 255 : status;
    }
    if (eq(cmd, "break") || eq(cmd, "continue")) {
        flow = cmd[0] == 'b' ? BREAK : CONTINUE;
        return 0;
    }
    if (eq(cmd, "mem"))
        return memory_info(cmd, n > 1 ? v[1] : "");
    if (eq(cmd, "help"))
        return show_help(n, v);
    if (eq(cmd, "history"))
        return history_cmd(n, v);
    if (eq(cmd, "color")) {
        color = n < 2 || !eq(v[1], "off");
        return assign("NO_COLOR", color ? "" : "1", 1);
    }
    if (eq(cmd,"install") || eq(cmd,"hw") || eq(cmd,"usb") || eq(cmd, "recover") || eq(cmd, "cpu") || eq(cmd, "edit") || eq(cmd, "disk") || eq(cmd, "memtest") || eq(cmd, "reboot")) {
        if (!interactive || tty(0, 0) != 1 || tty(1, 0) != 1 || tty(2, 0) != 1)
            return fail("interactive console only\n");
        char line[512];
        if (!join(line, sizeof line, cmd, n > 1 ? " " : ""))
            return 1;
        if (n > 1 && !join(line, sizeof line, line, v[1]))
            return fail("path too long\n");
        if (eq(cmd,"install") || eq(cmd,"recover") || eq(cmd,"usb") || eq(cmd,"hw"))
            for(int i=2;i<n;i++)
                if(!join(line,sizeof line,line," ") || !join(line,sizeof line,line,v[i])) return fail("command too long\n");
        int r = call(SYS_MAINT, (uintptr_t)line, len(line), 0, 0, 0);
        return r < 0 ? report(cmd, r) : 0;
    }
    return manage(n, v);
}
static int redirect(int child, Stage *s) {
    for (int i = 0; i < s->nr; i++) {
        int k = s->redir[i].kind;
        char *p = s->redir[i].path;
        int fd = k == IN ? 0 : k >= ERR ? 2 : 1;
        int flags = k == MERGE ? 1
                    : k == IN
                        ? O_READ
                        : O_WRITE | O_CREATE | ((k == APP || k == ERRAPP) ? O_APPEND : O_TRUNC);
        int rc = call(SYS_REDIRECT, child, fd, (uintptr_t)p, k == MERGE ? 0 : len(p), flags);
        if (rc < 0)
            return report(p, rc);
    }
    return 0;
}
static int builtin(Stage *s) {
    int saved[3], result = 1;
    if (!s->nr)
        return local(s->n, s->args);
    for (int i = 0; i < 3; i++) {
        saved[i] = dup(i);
        if (saved[i] < 0) {
            while (i)
                close(saved[--i]);
            return fail("dup failed\n");
        }
    }
    if (!redirect(0, s))
        result = local(s->n, s->args);
    for (int i = 0; i < 3; i++) {
        call(SYS_REDIRECT, 0, i, 0, 0, saved[i]);
        close(saved[i]);
    }
    return result;
}
static int findpath(const char *cmd, char *buf) {
    if (contains(cmd, '/'))
        return join(buf, 513, cmd, "");
    const char *path = lookup("PATH");
    while (*path) {
        int n = 0;
        while (*path && *path != ':') {
            if (n >= 510)
                return 0;
            buf[n++] = *path++;
        }
        if (*path)
            path++;
        if (!n)
            continue;
        if (buf[n - 1] != '/')
            buf[n++] = '/';
        FileInfo st;
        if (join(buf + n, 513 - n, cmd, "") && stat(buf, &st) == 0 && !st.directory)
            return 1;
    }
    return 0;
}
static int prepare(Stage *s, int groupid, int envlen) {
    char *cmd = s->args[0], file[513];
    int count = 0, start = 0;
    int linux_abi = eq(cmd, "linux");
    int trace = linux_abi && s->n > 1 && eq(s->args[1], "--trace");
    if (linux_abi) {
        start = 1 + trace;
        if (s->n <= start || !*s->args[start])
            return -EINVAL;
        // Do not prepend a launcher or rewrite argv[0]. A bare name
        // selects /bin by the same loader rule as native PREPARE.
    } else if (eq(cmd, "help") || eq(cmd, "jobs") || eq(cmd, "history")) {
        count = pack(packed, 0, sizeof packed, "/bin/sh");
        count = pack(packed, count, sizeof packed, "--snapshot");
        count = pack(packed, count, sizeof packed, cmd);
        if (eq(cmd, "help"))
            start = 1;
        else {
            if (s->n > 1)
                return -EINVAL;
            if (eq(cmd, "history"))
                count = history_snapshot(count);
            start = s->n;
        }
    } else if (eq(cmd,"fetch") || eq(cmd,"ping") || eq(cmd,"resolve")) {
        count = pack(packed,0,sizeof packed,"/bin/net");
    } else if (inwords(cmd, tools) || eq(cmd, "cd") || eq(cmd, "export") || eq(cmd, "unset")) {
        count = pack(packed, 0, sizeof packed, "/bin/box");
    } else {
        if (eq(cmd, "cp"))
            cmd = "copy";
        if (!findpath(cmd, file))
            return -ENOENT;
        count = pack(packed, 0, sizeof packed, file);
        start = 1;
    }
    for (int i = start; i < s->n; i++)
        count = pack(packed, count, sizeof packed, s->args[i]);
    if (count < 0 || envlen < 0)
        return -E2BIG;
    if (linux_abi)
        return prepare_linux(packed, count, envbuf, envlen, groupid, trace);
    return call(SYS_PREPARE, (uintptr_t)packed, count, (uintptr_t)envbuf, envlen, (uint32_t)groupid);
}
static int launch(int ns, int bg, int at) {
    Stage *s = &stages[0];
    if (!bg && ns == 1 &&
        (equal(s->args[0]) || eq(s->args[0], "mem") || inwords(s->args[0], locals)))
        return builtin(s);
    for (int i = 0; i < ns; i++) {
        char *op = stages[i].args[0];
        if (inwords(op, locals) && !eq(op, "cd") && !eq(op, "export") && !eq(op, "unset") &&
            !eq(op, "history") && !eq(op, "jobs") && !eq(op, "help"))
            return fail("shell control requires a standalone foreground command\n");
    }
    Job *j = newjob();
    if (!j)
        return fail("jobs: out of memory\n");
    int envlen = environment();
    join(j->name, sizeof j->name, s->args[0], ns > 1 ? " | ..." : "");
    for (int i = 0; i < ns; i++) {
        int child = prepare(&stages[i], j->id, envlen);
        if (child < 0) {
            cancel(j);
            context(at);
            if (eq(stages[i].args[0], "linux") && child == -ELINUX_DYNAMIC)
                fail("linux: dynamic/PIE unsupported\n");
            else if (eq(stages[i].args[0], "linux") && child == -ELINUX_ARCH)
                fail("linux: need x86-64\n");
            else if (eq(stages[i].args[0], "linux") && child == -ELINUX_CPU)
                fail("linux: CPU lacks SYSCALL\n");
            else if (eq(stages[i].args[0], "linux") && child == -EINVAL)
                fail("usage: linux [--trace] PROGRAM [ARG ...]\n");
            else
                report(stages[i].args[0], child);
            return child == -ENOENT ? 127 : 126;
        }
        if (!i)
            j->id = child;
        j->pid[j->n++] = child;
        if (eq(stages[i].args[0], "jobs")) {
            int rc = seed_jobs(child);
            if (rc < 0) {
                cancel(j);
                return report("jobs", rc);
            }
        }
        if (i && call(SYS_CONNECT, child, j->pid[i - 1], 0, 0, 0) < 0) {
            cancel(j);
            return fail("pipe failed\n");
        }
    }
    for (int i = 0; i < ns; i++)
        if (redirect(j->pid[i], &stages[i])) {
            cancel(j);
            return 1;
        }
    if (group(j->id, bg ? 2 : 1) < 0) {
        cancel(j);
        return fail("start failed\n");
    }
    if (bg) {
        lastpid = j->id;
        describe(j, "Running");
        return 0;
    }
    return finish(j, 1);
}
static int runpipe(int first, int end, int bg) {
    size_t mark = used;
    int ns = 0, rc = 1;
    overflow = 0;
    for (int i = first; i < end;) {
        if (ns == NSTAGE)
            goto limit;
        Stage *s = &stages[ns++];
        s->n = s->nr = 0;
        while (i < end && tok[i].kind != PIPE) {
            int k = tok[i].kind;
            if (k == WORD)
                s->n = word(i, s->args, s->n);
            else {
                char *p = "stderr";
                int glob = 0;
                if (k != MERGE)
                    p = expand(++i, &glob);
                if (glob || !*p) {
                    fail("ambiguous redirect\n");
                    goto done;
                }
                s->redir[s->nr++] = (Redir){k, p};
            }
            if (overflow)
                goto limit;
            i++;
        }
        i++;
        if (!s->n || !*s->args[0]) {
            fail("empty command\n");
            goto done;
        }
    }
    rc = launch(ns, bg, first);
    goto done;
limit:
    fail("argument or expansion limit exceeded\n");
done:
    used = mark;
    return rc;
}
// Execute validated ranges. A loop's expanded values stay below the arena
// mark for its body, so nested commands can reuse the same scratch area.
static void execute(int at, int end) {
    int prev = SEMI;
    while (at < end && !flow) {
        if (sep(at)) {
            at++;
            prev = SEMI;
            continue;
        }
        int cond = match(at, "if"), iter = match(at, "for"), wh = match(at, "while");
        if (cond || iter || wh) {
            int marker = tok[at].link, finish_at = tok[marker].link;
            int stop = at + 1;
            while (stop < marker && !sep(stop))
                stop++;
            if (cond) {
                status = runpipe(at + 1, stop, 0);
                int alt = match(finish_at, "else"), last = alt ? tok[finish_at].link : finish_at;
                if (!status)
                    execute(marker + 1, finish_at);
                else if (alt)
                    execute(finish_at + 1, last);
                else
                    status = 0;
                at = last + 1;
            } else {
                size_t mark = used;
                char *items[ARGC], *key = 0;
                int n = 0, glob = 0;
                if (iter) {
                    overflow = 0;
                    key = expand(at + 1, &glob);
                    for (int i = at + 3; i < stop; i++)
                        n = word(i, items, n);
                    if (overflow) {
                        status = fail("for expansion limit\n");
                        used = mark;
                        return;
                    }
                }
                status = 0;
                for (int i = 0;; i++) {
                    if (iter) {
                        if (i == n)
                            break;
                        if (assign(key, items[i], 0)) {
                            status = 1;
                            break;
                        }
                    } else if (runpipe(at + 1, stop, 0) != 0)
                        break;
                    execute(marker + 1, finish_at);
                    if (flow == EXIT || status == 130 || status == 148)
                        break;
                    if (flow == BREAK) {
                        flow = 0;
                        break;
                    }
                    flow = 0;
                }
                used = mark;
                at = finish_at + 1;
            }
            prev = SEMI;
            continue;
        }
        int start = at;
        while (at < end && tok[at].kind >= PIPE)
            at++;
        while (at < end && (tok[at].kind == WORD || tok[at].kind >= PIPE))
            at++;
        int next = at < end ? tok[at++].kind : END;
        if (!((prev == AND && status != 0) || (prev == OR && status == 0))) {
            status = runpipe(start, at - (next != END), next == BG);
            if (status == 130 || status == 148)
                return;
        }
        prev = next;
    }
}
