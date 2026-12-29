static int readprefs(int *light, int *lang, int *speed, int *small) {
    char b[64];
    int fd = open("/desktop.conf", O_READ);
    if (fd < 0)
        return 0;
    int n = read(fd, b, sizeof b);
    close(fd);
    const char sample[] = "light=0\nru=0\nspeed=2\nsmall=0\n";
    if (n != (int)sizeof sample - 1)
        return 0;
    for (int i = 0; i < n; i++)
        if (i != 6 && i != 11 && i != 19 && i != 27 && b[i] != sample[i])
            return 0;
    if (b[6] < '0' || b[6] > '1' || b[11] < '0' || b[11] > '1' || b[19] < '1' || b[19] > '4')
        return 0;
    if (b[27] != '0' && b[27] != '1')
        return 0;
    *small = b[27] - '0';
    *light = b[6] - '0';
    *lang = b[11] - '0';
    *speed = b[19] - '0';
    return 1;
}
