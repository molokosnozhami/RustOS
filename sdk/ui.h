#pragma once
enum {
    UP = 256,
    DOWN,
    LEFT,
    RIGHT,
    HOME_KEY,
    END_KEY,
    DELETE_KEY,
    PREV_WORD,
    NEXT_WORD,
    PAGE_UP,
    PAGE_DOWN,
    RUS,
    ENG
};
static int readkey(void) {
    int b = tty(0, 4);
    if (b != 27)
        return b;
    b = tty(0, 4);
    if (b == 'b' || b == 'f')
        return b == 'b' ? PREV_WORD : NEXT_WORD;
    if (b != '[' && b != 'O')
        return 0;
    int n = 0, mod = 0;
    for (int k = 0; k < 12; k++) {
        b = tty(0, 4);
        if (b >= '0' && b <= '9') {
            n = (n * 10 + b - '0') % 1000;
            continue;
        }
        if (b == ';') {
            mod = 1;
            n = 0;
            continue;
        }
        if (b == '~')
            return n == 1 || n == 7   ? HOME_KEY
                   : n == 4 || n == 8 ? END_KEY
                   : n == 3           ? DELETE_KEY
                   : n == 5           ? PAGE_UP
                   : n == 6           ? PAGE_DOWN
                                      : 0;
        if (b == 'A')
            return UP;
        if (b == 'B')
            return DOWN;
        if (b == 'C')
            return mod ? NEXT_WORD : RIGHT;
        if (b == 'D')
            return mod ? PREV_WORD : LEFT;
        if (b == 'H')
            return HOME_KEY;
        if (b == 'F')
            return END_KEY;
        if (b == 'R')
            return RUS;
        if (b == 'E')
            return ENG;
        break;
    }
    return 0;
}
static inline void move_by(int n, char op) {
    if (n) {
        char s[24] = "\033[";
        int k = decimal(s + 2, n);
        s[k + 2] = op;
        s[k + 3] = 0;
        print(s);
    }
}
static inline void frame(const char *title, int color) {
    print("\033[?25l\033[H\033[2J");
    if (color)
        print("\033[96m");
    print("+-- RustOS / ");
    print(title);
    print(" ---------------------------------------------------------+\n");
    if (color)
        print("\033[0m");
}
static inline void footer(const char *keys, int color) {
    print("\033[24;1H");
    if (color)
        print("\033[7m");
    print("| ");
    print(keys);
    print(" |");
    if (color)
        print("\033[0m");
}
static inline void restore(void) {
    print("\033[0m\033[?25h\033[H\033[2J");
    tty(0, 2);
}
