// The supported MPEG-1 Systems profile uses 2048-byte packs/sectors, one
// E0 (24 Hz, square pixels, I/P), optional C0 (MP2 48 kHz stereo CBR).
// Read an index once, not the movie: duration and the *input* picture
// count must not come from successful decoder callbacks. All offsets are
// elementary stream byte offsets except file, which is a RustFS offset.
enum { SECTOR = 2048, TPF = 2000, MP2 = 1152, SLOTS = 2048 };
typedef struct { long file, video, audio; } Anchor;
typedef struct { long bytes, frame; } Key;
static Anchor index13[SLOTS], cursor13;
static Key key13[SLOTS];
static int anchors, keys;
static long key_step = 1, gops, size13, total, audio_size, trim, read_ms;
static int vw, vh, mp2bytes, input_fd = -1;
static uint8_t input[8192];
static int pos, end;
static long vpts = -1, apts = -1;

static void read13(void) {
    long began = time_ms();
    pos = end = 0;
    while (end < (int)sizeof input && end + cursor13.file < size13) {
        long n = read(input_fd, input + end, sizeof input - end);
        if (n <= 0)
            stop13(EIO);
        end += n;
    }
    read_ms += time_ms() - began;
}
// At most one media PES in a sector, possibly with pack, system and
// padding headers. Never inspect a byte past the declared PES boundary.
typedef struct { uint8_t *p; int n, video; } Packet;
static Packet packet(void) {
    Packet q = {0};
    if (pos == end)
        read13();
    if (end - pos < SECTOR)
        stop13(EIO);
    uint8_t *p = input + pos, *limit = p + SECTOR;
    pos += SECTOR;
    cursor13.file += SECTOR;
    while (p < limit) {
        if (limit - p < 6 || p[0] || p[1] || p[2] != 1)
            stop13(ENOEXEC);
        int type = p[3];
        int n = type == 0xba ? 12 : 6 + (p[4] << 8) + p[5];
        if (n > limit - p || (type == 0xba && (p[4] >> 4) != 2))
            stop13(EINVAL);
        uint8_t *b = p + 6;
        p += n;
        if (type == 0xba || type == 0xbb || type == 0xbe)
            continue;
        if (q.n || (type != 0xc0 && type != 0xe0))
            stop13(ENOEXEC);
        while (b < p && *b == 0xff)
            ++b;
        if (p - b >= 2 && (*b >> 6) == 1)
            b += 2;
        if (b == p)
            stop13(EINVAL);
        int marker = *b >> 4;
        if (marker == 2 || marker == 3) {
            int header = marker == 2 ? 5 : 10;
            if (p - b <= header || !(b[0] & b[2] & b[4] & 1))
                stop13(EINVAL);
            long *first = type == 0xe0 ? &vpts : &apts;
            if (*first < 0)
                *first = ((long)(b[0] & 14) << 29) + (b[1] << 22) +
                         ((b[2] >> 1) << 15) + (b[3] << 7) + (b[4] >> 1);
            b += header;
        } else if (*b++ != 15 || b == p)
            stop13(ENOEXEC);
        q = (Packet){b, p - b, type == 0xe0};
    }
    return q;
}

static void record_key(long bytes) {
    if (gops++ % key_step)
        return;
    if (keys == SLOTS) {
        for (int i = 0; i < SLOTS / 2; ++i)
            key13[i] = key13[i * 2];
        keys /= 2;
        key_step *= 2;
    }
    key13[keys++] = (Key){bytes, total};
}
// Rolling prefix includes start codes split over PES boundaries.
static void video_index(Packet q) {
    static uint32_t prefix = 0xffffffff, sequence;
    static int sequence_left, picture_left, need_intra;
    for (int i = 0; i < q.n; ++i) {
        int b = q.p[i];
        if (sequence_left) {
            sequence = sequence << 8 | b;
            if (!--sequence_left) {
                int w = sequence >> 20, h = sequence >> 8 & 4095;
                if ((vw && (vw != w || vh != h)) || w < 16 || h < 16 ||
                    w > 640 || h > 360 || ((w | h) & 1) || (sequence & 255) != 0x12)
                    stop13(ENOEXEC);
                vw = w;
                vh = h;
            }
        }
        if (picture_left && !--picture_left) {
            int coding = b >> 3 & 7;
            if (!vw || (coding != 1 && (need_intra || coding != 2)))
                stop13(ENOEXEC);
            need_intra = 0;
            ++total;
        }
        prefix = (prefix << 8) | b;
        if (prefix == 0x1b3) {
            record_key(cursor13.video + i - 3);
            sequence_left = 4;
            need_intra = 1;
        } else if (prefix == 0x100)
            picture_left = 2;
    }
    cursor13.video += q.n;
}
static void audio_index(Packet q) {
    static unsigned head;
    for (int i = 0; i < q.n; ++i) {
        long off = cursor13.audio + i;
        if (!mp2bytes || off % mp2bytes < 4) {
            head = (head << 8) | q.p[i];
            if (off == 3 || (mp2bytes && off % mp2bytes == 3)) {
                int bytes = (head >> 12 & 15) == 8 ? 384 : (head >> 12 & 15) == 10 ? 576 : 0;
                if ((head & 0xfffe0e00) != 0xfffc0400 || (head & 192) == 192 ||
                    !bytes || (mp2bytes && mp2bytes != bytes))
                    stop13(ENOEXEC);
                mp2bytes = bytes;
            }
        }
    }
    cursor13.audio += q.n;
}

static void inspect(const char *path) {
    FileInfo f;
    if (stat(path, &f) < 0 || f.directory || (input_fd = open(path, O_READ)) < 0)
        stop13(EIO);
    if (!f.size || f.size % SECTOR || f.size > (1UL << 37))
        stop13(EINVAL);
    size13 = f.size;
    long step = (size13 / SECTOR + SLOTS - 1) / SLOTS * SECTOR;
    while (cursor13.file < size13) {
        if (cursor13.file % step == 0)
            index13[anchors++] = cursor13;
        if (!(cursor13.file % 65536))
            loading13(cursor13.file * 100 / size13);
        Packet q = packet();
        if (q.video)
            video_index(q);
        else if (q.n)
            audio_index(q);
    }
    if (!total || !keys || vpts < 0 || key13[0].frame)
        stop13(ENOEXEC);
    audio_size = cursor13.audio;
    if (audio_size) {
        if (!mp2bytes || audio_size % mp2bytes || apts < 0 ||
            apts > vpts || vpts - apts > 9000)
            stop13(EINVAL);
        trim = ((vpts - apts) * 8 + 7) / 15;
        long diff = audio_size / mp2bytes * MP2 - trim - total * TPF;
        if (diff < -MP2 || diff > MP2)
            stop13(EINVAL);
    }
}
