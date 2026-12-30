// Modal front end. No device or layout decisions here.
static int wizard, first_row;
static char report[2048], digits[7], port[3];
static void request_install(const char *args) {
    full = 1;
    first_row = 0;
    digits[0] = 0;
    if (gui(41, len(args), args, (uintptr_t)report, sizeof report) < 0) {
        wizard = 0;
        warn("Installer: boot USB Live desktop");
        return;
    }
    print(report);
    wizard = *args ? 3 : 1;
    for (char *p = report; *p; ++p) {
        const char *q = "install apply ";
        int n = 0;
        while (q[n] && p[n] == q[n]) n++;
        if (!q[n]) wizard = 2;
    }
}
static void install_key(int k, int ch) {
    full = 1;
    int n = len(digits);
    if (k == 1) {
        if (wizard == 2) request_install("cancel");
        wizard = 0;
    } else if (k == 72 || k == 80) {
        first_row = clamp(first_row + (k == 72 ? -1 : 1), 0, 100);
    } else if (k == 14 && n) {
        digits[n-1] = 0;
    } else if (k == 28 && wizard == 3) {
        request_install("");
    } else if (k == 28 && n) {
        char a[32];
        if (wizard == 1) {
            copystr(port, digits, sizeof port);
            copystr(a, "plan ", sizeof a);
        } else {
            copystr(a, "apply ", sizeof a);
        }
        copystr(a + len(a), port, sizeof port);
        if (wizard == 2) {
            copystr(a + len(a), " ", 2);
            copystr(a + len(a), digits, sizeof digits);
        }
        request_install(a);
    } else if (ch >= '0' && ch <= '9' && n < (wizard == 1 ? 2 : 6) && wizard != 3) {
        digits[n] = ch;
        digits[n+1] = 0;
    }
}
static void draw_install(void) {
    int w = min(W - 24, 800), x = (W-w)/2;
    fill(x, 12, w, H-24, t.panel);
    border(x, 12, w, H-24, t.accent);
    txt(x+16, 28, "RustOS  /  USB Live  >  A/B     Esc: close    Up/Down: scroll", t.accent);
    int line = 0, cols = (w-32)/CW;
    for (char *p = report; *p;) {
        char buf[128];
        int i = 0;
        while (*p && *p != '\n' && i < cols) buf[i++] = *p++;
        if (*p == '\n') ++p;
        buf[i] = 0;
        int y = 60 + (line++ - first_row)*LH;
        if (y >= 60 && y < H-90) txt(x+16, y, buf, t.text);
    }
    first_row = min(first_row, max(0, line-1));
    fill(x+1, H-66, w-2, 52, t.sel);
    txt(x+16, H-48, wizard == 1 ? "Port + Enter: inspect" :
        wizard == 2 ? "Code + Enter: WRITE" : "Enter: inspect disks", t.text);
    txt(x+230, H-48, digits, t.accent);
    mark(x, 12, w, H-24);
}
