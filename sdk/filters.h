// Seekable inputs never need scratch space on disk. A pipe cannot be
// rewound, so keep its unconsumed bytes in order: front, RustFS, rear.
// The buffers are allocated only in the process running the filter.
#pragma once
enum { REAR = 8 * BLOCK };
typedef struct {
    unsigned char *front, *rear;
    size_t off, unread, head, used;
    uint64_t disk;
} Queue;

static int temporary_error(int rc) { return report("temporary storage", rc < 0 ? rc : -EIO); }

static int clear_queue(Queue *q) {
    if (q->disk) {
        int rc = call(SYS_SPOOL, 0, 0, 0, 0, 0);
        if (rc < 0)
            return temporary_error(rc);
    }
    q->off = q->unread = q->head = q->used = q->disk = 0;
    return 0;
}
static size_t rear_span(Queue *q) { return q->used < REAR - q->head ? q->used : REAR - q->head; }
static void drop_rear(Queue *q, size_t n) {
    q->head = (q->head + n) % REAR;
    q->used -= n;
}
static int enqueue(Queue *q, const unsigned char *src, size_t n) {
    while (n) {
        if (q->used == REAR) {
            size_t take = rear_span(q);
            if (take > BLOCK)
                take = BLOCK;
            int rc = call(SYS_SPOOL, 1, (uintptr_t)(q->rear + q->head), take, 0, 0);
            if (rc != (int)take)
                return temporary_error(rc);
            drop_rear(q, take);
            q->disk += take;
        }
        size_t pos = (q->head + q->used) % REAR;
        size_t room = REAR - q->used;
        if (room > REAR - pos)
            room = REAR - pos;
        if (room > n)
            room = n;
        for (size_t j = 0; j < room; j++)
            q->rear[pos + j] = src[j];
        q->used += room;
        src += room;
        n -= room;
    }
    return 0;
}

// Either print the entire queue, or evict exactly one complete line.
// Pop disk data in blocks, even when evicting very short lines.
static int drain(Queue *q, int evict) {
    while (q->unread || q->disk || q->used) {
        if (!q->unread && q->disk) {
            int rc = call(SYS_SPOOL, 2, (uintptr_t)q->front, BLOCK, 0, 0);
            if (rc <= 0 || (uint64_t)rc > q->disk)
                return temporary_error(rc);
            q->disk -= rc;
            q->off = 0;
            q->unread = rc;
        }
        unsigned char *src = q->unread ? q->front + q->off : q->rear + q->head;
        size_t n = q->unread ? q->unread : rear_span(q);
        int newline = 0;
        if (evict) {
            for (size_t i = 0; i < n; i++)
                if (src[i] == '\n') {
                    n = i + 1;
                    newline = 1;
                    break;
                }
        } else if (sendbuf(src, n))
            return output_error;
        if (q->unread) {
            q->off += n;
            q->unread -= n;
        } else
            drop_rear(q, n);
        if (newline)
            return 0;
    }
    return 0;
}

static int tail_pipe(int fd, Queue *q, int limit) {
    unsigned char chunk[BLOCK];
    int lines = 0, new_line = 1;
    for (;;) {
        int n = read(fd, chunk, BLOCK);
        if (n < 0)
            return report("tail", n);
        if (!n)
            return drain(q, 0);
        for (int i = 0; i < n;) {
            // Evict before appending, and only on seeing an actual next
            // byte. A final LF does not create an extra empty line.
            if (new_line) {
                if (lines == limit) {
                    if (limit == 1 ? clear_queue(q) : drain(q, 1))
                        return 1;
                } else
                    lines++;
            }
            int start = i;
            while (i < n && chunk[i++] != '\n')
                ;
            new_line = chunk[i - 1] == '\n';
            if (enqueue(q, chunk + start, i - start))
                return 1;
        }
    }
}

// RustFS chains run forward. Cache recent line starts, not line contents.
// For larger -n, a second forward scan skips the unwanted lines. Never
// repeatedly seek backwards a block at a time through a linked file.
static int tail_file(int fd, int64_t base, uint64_t limit, uint64_t *offsets) {
    unsigned char chunk[BLOCK];
    const size_t count = BLOCK / sizeof *offsets;
    uint64_t lines = 0, pos = base;
    int new_line = 1;
    for (;;) {
        int n = read(fd, chunk, BLOCK);
        if (n < 0)
            return report("tail", n);
        if (!n)
            break;
        for (int i = 0; i < n; i++) {
            if (new_line)
                offsets[lines++ % count] = pos + i;
            new_line = chunk[i] == '\n';
        }
        pos += n;
    }
    if (!lines)
        return 0;
    uint64_t skip = lines > limit ? lines - limit : 0;
    if (skip && limit <= count) {
        base = offsets[skip % count];
        skip = 0;
    }
    int64_t at = seek(fd, base, 0);
    if (at < 0)
        return report("tail", at);
    for (;;) {
        int n = read(fd, chunk, BLOCK);
        if (n < 0)
            return report("tail", n);
        if (!n)
            return 0;
        int i = 0;
        while (skip && i < n)
            if (chunk[i++] == '\n')
                skip--;
        if (i < n && sendbuf(chunk + i, n - i))
            return output_error;
    }
}

static int replay(int fd, int64_t begin, uint64_t bytes, int64_t resume, unsigned char *buf) {
    int64_t rc = seek(fd, begin, 0);
    if (rc < 0)
        return report("grep", rc);
    while (bytes) {
        int n = read(fd, buf, bytes < BLOCK ? bytes : BLOCK);
        if (n <= 0)
            return report("grep", n < 0 ? n : -EIO);
        if (sendbuf(buf, n))
            return output_error;
        bytes -= n;
    }
    rc = seek(fd, resume, 0);
    return rc < 0 ? report("grep", rc) : 0;
}

// KMP keeps only the length of the matched prefix across input chunks.
// Before the first match we may need to replay the beginning of a line.
// After it, forward everything up to LF without waiting for the line to end.
static int grep_stream(int fd, int64_t base, Queue *q, const unsigned char *pattern, size_t m,
                       uint16_t *prefix) {
    unsigned char chunk[BLOCK];
    if (m)
        prefix[0] = 0;
    for (size_t i = 1, k = 0; i < m; i++) {
        while (k && pattern[i] != pattern[k])
            k = prefix[k - 1];
        if (pattern[i] == pattern[k])
            k++;
        prefix[i] = k;
    }
    int pipe = base == -ESPIPE, matched = 0, emit = 0;
    uint64_t carry = 0;
    size_t k = 0;
    for (;;) {
        int n = read(fd, chunk, BLOCK);
        if (n < 0)
            return report("grep", n);
        if (!n)
            return !matched;
        int run = -1;
        for (int i = 0; i < n;) {
            int start = i;
            while (i < n && chunk[i] != '\n') {
                unsigned char b = chunk[i++];
                if (emit || k == m)
                    continue;
                while (k && pattern[k] != b)
                    k = prefix[k - 1];
                if (pattern[k] == b)
                    k++;
            }
            int lf = i < n;
            if (lf)
                i++;
            if (!emit && k == m) {
                if (carry) {
                    int rc =
                        pipe ? drain(q, 0) : replay(fd, base - carry, carry, base + n, q->front);
                    if (rc)
                        return rc;
                }
                matched = emit = 1;
            }
            if (emit) {
                if (run < 0)
                    run = start;
            } else {
                if (run >= 0 && sendbuf(chunk + run, start - run))
                    return output_error;
                run = -1;
                if (!lf) {
                    if (pipe && enqueue(q, chunk + start, i - start))
                        return 1;
                    carry += i - start;
                } else if (pipe && carry && clear_queue(q))
                    return 1;
            }
            if (lf) {
                k = carry = 0;
                emit = 0;
            }
        }
        if (run >= 0 && sendbuf(chunk + run, n - run))
            return output_error;
        if (!pipe)
            base += n;
    }
}

static int filter(int fd, int limit, const char *pattern) {
    if (!pattern && !limit)
        return 0;
    int64_t base = seek(fd, 0, 1);
    if (base < 0 && base != -ESPIPE)
        return report("input", base);
    size_t m = pattern ? len(pattern) : 0;
    // ABI v1 limits argv to 16 KiB, so every prefix length fits in u16.
    size_t buffers = BLOCK + (base == -ESPIPE ? REAR : 0);
    int64_t ptr = pages((buffers + m * sizeof(uint16_t) + 4095) / 4096);
    if (ptr < 0)
        return report("filter", ptr);
    Queue q = {.front = (unsigned char *)ptr, .rear = (unsigned char *)(ptr + BLOCK)};
    if (!pattern)
        return base == -ESPIPE ? tail_pipe(fd, &q, limit)
                               : tail_file(fd, base, limit, (uint64_t *)ptr);
    return grep_stream(fd, base, &q, (const unsigned char *)pattern, m,
                       (uint16_t *)(ptr + buffers));
}
