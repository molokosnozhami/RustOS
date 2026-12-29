#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "../sdk/sh/parse.h"

int main(int argc, char **argv) {
    // Exceed both the input chunk and block limits without requiring a
    // single large block. A syntax error at EOF must prevent line 1.
    if (argc == 2) {
        FILE *f = fopen(argv[1], "wx");
        assert(f);
        fputs("echo NO > guard\n", f);
        for (int i = 0; i < 2048; ++i)
            fputs("# padding\n", f);
        fputs("echo 'unfinished\n", f);
        assert(fclose(f) == 0);
    }
    assert(parse("echo '' 'a | b' \"2>&1\" \\; x#y # ||") == 1);
    assert(nt == 6 && match(1, "''") && match(5, "x#y"));
    assert(parse("cat < log | count 2>> file && echo yes || echo no; sleep 1 &") == 1);
    assert(tok[1].kind == IN && tok[3].kind == PIPE && tok[5].kind == ERRAPP);
    assert(parse("if test -e f; then\nfor a in x y; do echo $a; done\nelse false; fi") == 1);
    assert(match(tok[0].link, "then") && match(tok[tok[0].link].link, "else"));
    assert(parse("for a in one two\ndo\necho $a\n") == 0);
    assert(parse("while true; do break; done") == 1);
    assert(parse("echo x > guard; echo 'oops") == -1 && where == 21);
    assert(parse("echo ok; cat 2>&1 >/out |") == -1);
    assert(parse("cat || || echo") == -1);
    assert(parse("cat > ;") == -1);
    assert(parse("cat << EOF") == -1);
    assert(parse("echo $(unsupported)") == -1);
    assert(parse("echo ${var:-default}") == -1);
    assert(parse("if true; do echo x; done") == -1);
    assert(parse("break") == -1);
    char many[LINE_CAP + 1] = {0};
    for (int i = 0; i < NTOK + 1; i++)
        strcat(many, "a ");
    assert(parse(many) == -1 && where == NTOK * 2);
    many[0] = 0;
    for (int i = 0; i <= DEPTH; i++)
        strcat(many, "if true; then ");
    assert(parse(many) == -1 && strstr(why, "deep"));
    puts("PASS host lexer, compound syntax, error locations and bounds");
}
