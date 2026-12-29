// Shared by the freestanding shell and tools/test-parser.c. No I/O.
#pragma once
#define LINE_CAP 16384
#define NTOK 2048
#define NSTAGE 16
#define NREDIR 12
#define DEPTH 12
enum Kind { END, WORD, SEMI, NL, AND, OR, BG, PIPE, IN, OUT, APP, ERR, ERRAPP, MERGE };
typedef struct {
    int kind, off, n, link;
} Token;
static Token tok[NTOK + 1];
static int nt, where;
static const char *why, *src;
static int problem(int pos, const char *msg) {
    where = pos;
    why = msg;
    return -1;
}
static int space(char c) { return c == ' ' || c == '\t' || c == '\r'; }
static int letter(char c) { return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '_'; }
static int digit(char c) { return c >= '0' && c <= '9'; }
static int match(int i, const char *s) {
    if (i >= nt || tok[i].kind != WORD)
        return 0;
    int j = 0;
    while (j < tok[i].n && s[j] && s[j] == src[tok[i].off + j])
        j++;
    return j == tok[i].n && !s[j];
}
static int opchar(char c) {
    return c == ';' || c == '&' || c == '|' || c == '<' || c == '>' || c == '\n';
}
static int lex(const char *s) {
    int i = 0;
    src = s;
    nt = 0;
    why = "incomplete command";
    where = 0;
    while (s[i]) {
        if (space(s[i])) {
            i++;
            continue;
        }
        if (s[i] == '#') {
            while (s[i] && s[i] != '\n')
                i++;
            continue;
        }
        if (nt == NTOK)
            return problem(i, "too many tokens");
        int a = i, k = WORD;
        char c = s[i];
        if (c == '2' && s[i + 1] == '>') {
            i += 2;
            k = ERR;
            if (s[i] == '>') {
                i++;
                k = ERRAPP;
            } else if (s[i] == '&' && s[i + 1] == '1' && !digit(s[i + 2])) {
                i += 2;
                k = MERGE;
            }
        } else if (opchar(c)) {
            ++i;
            if ((c == '&' && s[i] == '>') || (c == '|' && s[i] == '&'))
                return problem(a, "unsupported redirection");
            k = c == ';'    ? SEMI
                : c == '\n' ? NL
                : c == '<'  ? IN
                : c == '>'  ? OUT
                : c == '&'  ? BG
                            : PIPE;
            if (s[i] == c && (c == '&' || c == '|' || c == '>')) {
                i++;
                k = c == '&' ? AND : c == '|' ? OR : APP;
            }
        } else {
            int q = 0;
            while ((c = s[i])) {
                if (!q && (space(c) || opchar(c)))
                    break;
                if (q != '\'' && c == '\\') {
                    if (!s[i + 1])
                        return problem(i, "trailing escape");
                    i += 2;
                    continue;
                }
                if (c == '\'' || c == '"') {
                    if (q == c)
                        q = 0;
                    else if (!q)
                        q = c;
                } else if (q != '\'') {
                    if (c == '$' && s[i + 1] == '{') {
                        int start = i;
                        i += 2;
                        if (!letter(s[i]))
                            return problem(start, "expected variable name");
                        while (letter(s[i]) || digit(s[i]))
                            i++;
                        if (s[i] != '}')
                            return problem(start, "unsupported substitution");
                    } else if (c == '\x60' || (c == '$' && s[i + 1] == '(') ||
                               (!q && (c == '(' || c == ')' || c == '{' || c == '}'))) {
                        return problem(i, "unsupported shell expression");
                    }
                }
                i++;
            }
            if (q)
                return problem(a, "unclosed quote");
            if ((s[i] == '<' || s[i] == '>') && i - a == 1 && digit(s[a]))
                return problem(a, "unsupported descriptor");
        }
        tok[nt++] = (Token){k, a, i - a, 0};
    }
    tok[nt] = (Token){END, i, 0, 0};
    return 0;
}
static int closing(int i) {
    return match(i, "then") || match(i, "else") || match(i, "fi") || match(i, "do") ||
           match(i, "done");
}
static int sep(int i) { return tok[i].kind == NL || tok[i].kind == SEMI; }
static void newlines(int *p) {
    while (tok[*p].kind == NL)
        (*p)++;
}
static int pipeline(int *p) {
    int count = 0;
    for (;;) {
        int args = 0, redirs = 0;
        if (++count > NSTAGE)
            return problem(tok[*p].off, "pipeline too long");
        for (;;) {
            int k = tok[*p].kind;
            if (k == WORD && !args &&
                (match(*p, "case") || match(*p, "until") || match(*p, "function") ||
                 match(*p, "elif") || match(*p, "[[") || match(*p, "if") || match(*p, "for") ||
                 match(*p, "while") || closing(*p)))
                return problem(tok[*p].off, "unexpected construct in pipeline");
            if (k == WORD) {
                args++;
                (*p)++;
                continue;
            }
            if (k < IN)
                break;
            if (++redirs > NREDIR)
                return problem(tok[*p].off, "too many redirects");
            (*p)++;
            if (k != MERGE) {
                if (tok[*p].kind != WORD)
                    return problem(tok[*p].off, "missing redirect target");
                (*p)++;
            }
        }
        if (!args)
            return problem(tok[*p].off, "expected command");
        if (tok[*p].kind != PIPE)
            return 0;
        (*p)++;
    }
}
// Links pair compound commands with their body, alternate and end.
// 1 = complete; 0 = need another line; -1 = syntax error.
static int sequence(int *p, int depth, int loop) {
    if (depth > DEPTH)
        return problem(tok[*p].off, "nesting too deep");
    newlines(p);
    while (*p < nt && !closing(*p)) {
        int at = *p;
        int cond = match(at, "if"), iter = match(at, "for"), wh = match(at, "while");
        if (cond || iter || wh) {
            (*p)++;
            if (iter) {
                if (*p >= nt)
                    return 0;
                Token var = tok[*p];
                if (var.kind != WORD || !letter(src[var.off]))
                    return problem(var.off, "expected for variable");
                for (int v = 1; v < var.n; v++)
                    if (!letter(src[var.off + v]) && !digit(src[var.off + v]))
                        return problem(var.off, "invalid for variable");
                (*p)++;
                if (!match(*p, "in"))
                    return problem(tok[*p].off, "expected in");
                (*p)++;
                while (tok[*p].kind == WORD)
                    (*p)++;
            } else if (pipeline(p) < 0)
                return -1;
            if (*p == nt)
                return 0;
            if (!sep(*p))
                return problem(tok[*p].off, "expected ; or newline");
            (*p)++;
            newlines(p);
            if (*p == nt)
                return 0;
            if (!match(*p, cond ? "then" : "do"))
                return problem(tok[*p].off, cond ? "expected then" : "expected do");
            tok[at].link = *p;
            int marker = (*p)++;
            int r = sequence(p, depth + 1, loop || !cond);
            if (r <= 0)
                return r;
            tok[marker].link = *p;
            if (cond && match(*p, "else")) {
                marker = (*p)++;
                r = sequence(p, depth + 1, loop);
                if (r <= 0)
                    return r;
                tok[marker].link = *p;
            }
            if (!match(*p, cond ? "fi" : "done"))
                return problem(tok[*p].off, cond ? "expected fi" : "expected done");
            (*p)++;
        } else {
            if (!loop && (match(at, "break") || match(at, "continue")))
                return problem(tok[at].off, "not in loop");
            int chain = 0;
            for (;;) {
                if (pipeline(p) < 0)
                    return -1;
                if (tok[*p].kind != AND && tok[*p].kind != OR)
                    break;
                chain = 1;
                (*p)++;
            }
            if (tok[*p].kind == BG) {
                if (chain)
                    return problem(tok[*p].off, "background logical lists unsupported");
                (*p)++;
                newlines(p);
                continue;
            }
        }
        if (*p == nt)
            break;
        if (!sep(*p))
            return problem(tok[*p].off, "expected separator");
        (*p)++;
        newlines(p);
    }
    if (!depth && *p != nt)
        return problem(tok[*p].off, "unexpected keyword");
    return !depth || *p < nt;
}
static int parse(const char *s) {
    if (lex(s) < 0)
        return -1;
    int i = 0;
    return sequence(&i, 0, 0);
}
