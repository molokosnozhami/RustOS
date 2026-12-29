#pragma once
#include "parse.h"
#define NV 48
#define NAM 48
#define VAL 1024
#define ARGC 124
typedef struct {
    char name[NAM], value[VAL];
    int exported;
} Variable;
static Variable vars[NV];
static int status, lastpid, self, argc_, flow, interactive;
static char **argv_;
static char cwd[513], num[32];
static char arena[131072], packed[16384], envbuf[4096];
static size_t used;
static int overflow;
enum { NORMAL, BREAK, CONTINUE, EXIT };
static int variable(const char *s, int create) {
    int empty = -1;
    for (int i = 0; i < NV; i++) {
        if (!vars[i].name[0]) {
            empty = i;
            continue;
        }
        if (eq(vars[i].name, s))
            return i;
    }
    if (!create || empty < 0 || !letter(*s) || len(s) >= NAM)
        return -1;
    for (int i = 1; s[i]; i++)
        if (!letter(s[i]) && !digit(s[i]))
            return -1;
    join(vars[empty].name, NAM, s, "");
    return empty;
}
static int assign(const char *name, const char *value, int ex) {
    if (value && len(value) >= VAL)
        return fail("variable too long\n");
    int i = variable(name, 1);
    if (i < 0)
        return fail("invalid name or variable table full\n");
    if (value)
        join(vars[i].value, VAL, value, "");
    if (ex)
        vars[i].exported = 1;
    return 0;
}
static char *lookup(const char *s) {
    if (eq(s, "PWD"))
        return cwd;
    if (eq(s, "?") || eq(s, "$") || eq(s, "!") || eq(s, "#")) {
        if (*s == '!' && !lastpid)
            return "";
        decimal(num, *s == '?' ? status : *s == '$' ? self : *s == '!' ? lastpid : argc_ - 1);
        return num;
    }
    if (digit(*s)) {
        int n = integer(s);
        return n >= 0 && n < argc_ ? argv_[n] : "";
    }
    int i = variable(s, 0);
    return i < 0 ? "" : vars[i].value;
}
static int pack(char *b, int n, int cap, const char *value) {
    if (n < 0)
        return -1;
    do {
        if (n == cap)
            return -1;
        b[n++] = *value;
    } while (*value++);
    return n;
}
static int environment(void) {
    int n = 0;
    for (int i = 0; i < NV; i++) {
        Variable *v = &vars[i];
        if (!v->exported)
            continue;
        n = pack(envbuf, n, sizeof envbuf, v->name);
        if (n < 1)
            return -1;
        envbuf[n - 1] = '=';
        n = pack(envbuf, n, sizeof envbuf, lookup(v->name));
        if (n < 0)
            return -1;
    }
    return n;
}
static void emit(char c) {
    if (used + 1 >= sizeof arena) {
        overflow = 1;
        return;
    }
    arena[used++] = c;
}
static void text(const char *p) {
    while (*p)
        emit(*p++);
}
static char *expand(int ix, int *glob) {
    Token t = tok[ix];
    int end = t.off + t.n, q = 0;
    char *start = arena + used;
    for (int i = t.off; i < end; i++) {
        char c = src[i];
        if (c == q) {
            q = 0;
            continue;
        }
        if (!q && (c == '\'' || c == '"')) {
            q = c;
            continue;
        }
        if (q != '\'' && c == '\\') {
            if (q == '"' && !contains("\"\\$", src[i + 1]))
                emit('\\');
            emit(src[++i]);
            continue;
        }
        if (q != '\'' && c == '$' && i + 1 < end) {
            char name[NAM];
            int n = 0, brace = src[i + 1] == '{';
            if (brace)
                i++;
            if (letter(src[i + 1])) {
                while (i + 1 < end && (letter(src[i + 1]) || digit(src[i + 1]))) {
                    if (n + 1 == NAM) {
                        overflow = 1;
                        return "";
                    }
                    name[n++] = src[++i];
                }
            } else if (digit(src[i + 1]) || contains("?!#$@", src[i + 1]))
                name[n++] = src[++i];
            if (brace)
                i++;
            if (n) {
                name[n] = 0;
                if (name[0] == '@') {
                    for (int j = 1; j < argc_; j++) {
                        if (j > 1)
                            emit(' ');
                        text(argv_[j]);
                    }
                } else {
                    const char *value = lookup(name);
                    if (!q && (contains(value, '*') || contains(value, '?')))
                        *glob = 1;
                    text(value);
                }
                continue;
            }
        }
        if (!q && (c == '*' || c == '?'))
            *glob = 1;
        emit(c);
    }
    emit(0);
    return overflow ? "" : start;
}
static const char *nextchar(const char *s) {
    if (*s)
        s++;
    while ((*s & 0xc0) == 0x80)
        s++;
    return s;
}
static int wildcard(const char *p, const char *s) {
    const char *star = 0, *retry = 0;
    if (*s == '.' && *p != '.')
        return 0;
    while (*s) {
        if (*p == '*') {
            star = ++p;
            retry = s;
        } else if (*p == '?') {
            s = nextchar(s);
            p++;
        } else if (*p == *s) {
            p++;
            s++;
        } else if (star) {
            p = star;
            s = retry = nextchar(retry);
        } else
            return 0;
    }
    while (*p == '*')
        p++;
    return !*p;
}
static int word(int i, char **out, int n) {
    if (match(i, "\"$@\"") || match(i, "$@")) {
        for (int j = 1; j < argc_; j++) {
            if (n >= ARGC) {
                overflow = 1;
                break;
            }
            out[n++] = argv_[j];
        }
        return n;
    }
    int glob = 0, first = n;
    char *s = expand(i, &glob);
    if (glob) {
        char dir[513], name[57];
        int cut = 0;
        for (int k = 0; s[k]; k++)
            if (s[k] == '/')
                cut = k + 1;
        if (cut > 512) {
            overflow = 1;
            return n;
        }
        for (int k = 0; k < cut; k++)
            dir[k] = s[k];
        dir[cut] = 0;
        for (int k = 0;; k++) {
            int length = list(cut ? dir : ".", k, name, 56);
            if (length <= 0)
                break;
            name[length] = 0;
            if (!wildcard(s + cut, name))
                continue;
            if (n >= ARGC) {
                overflow = 1;
                return n;
            }
            out[n++] = arena + used;
            text(dir);
            text(name);
            emit(0);
        }
    }
    if (first == n) {
        if (n >= ARGC)
            overflow = 1;
        else
            out[n++] = s;
    }
    return n;
}
