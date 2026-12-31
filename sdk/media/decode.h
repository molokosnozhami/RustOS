// Fresh codec instances on each seek, in the same fixed-size arena. No
// reallocations: excessive PES interleaving is an unsupported stream.
#include <string.h>
#include <stdlib.h>
int abs(int n) { return n < 0 ? -n : n; }
static uint8_t *arena;
static size_t used, capacity;
static int video_kib = 256, audio_kib = 64;
static void *reserve13(size_t n) {
    if (n > capacity - used)
        stop13(ENOMEM);
    uint8_t *p = arena + used;
    used += (n + 15) & ~(size_t)15;
    return p;
}
#define PLM_MALLOC(n) reserve13(n)
#define PLM_REALLOC(p, n) (stop13(E2BIG), (void *)0)
#define PLM_FREE(p) ((void)(p))
#define PLM_NO_STDIO
#define PL_MPEG_IMPLEMENTATION
#include "../../third_party/pl_mpeg/pl_mpeg.h"

static plm_video_t *video;
static plm_audio_t *audio;
static plm_frame_t *frame;
static plm_buffer_t *vbuf, *abuf;
static long vskip, askip, sample, next_frame, decode_ms, decoded;
static int audio_eof;

// A load callback satisfies the active decoder and retains the other
// elementary stream. PLM may call with discard_read_bytes=false when it
// peeks across PES boundaries: never compact the peeked prefix then.
static void refill(plm_buffer_t *dst, void *ctx) {
    (void)ctx;
    while (cursor13.file < size13) {
        Packet q = packet();
        plm_buffer_t *b = q.video ? vbuf : abuf;
        if (!b || !q.n)
            continue;
        long *skip = q.video ? &vskip : &askip;
        if (*skip >= q.n) {
            *skip -= q.n;
            continue;
        }
        plm_buffer_write(b, q.p + *skip, q.n - *skip);
        *skip = 0;
        if (b == dst && plm_buffer_get_remaining(b) >= (b == abuf ? 576u : 144u))
            return;
    }
    dst->has_ended = TRUE;
}

static void allocate13(void) {
    // All three padded 4:2:0 frames, codec state, and compressed A/V.
    int area = ((vw + 15) & ~15) * ((vh + 15) & ~15);
    capacity = (area * 9 / 2 + 384 * 1024 + 4095) & ~4095;
    long base = pages(capacity / 4096);
    if (base < 0) {
        video_kib = 64;
        audio_kib = 32;
        capacity -= (384 - 64 - video_kib - audio_kib) * 1024;
        base = pages(capacity / 4096);
        if (base < 0)
            stop13(ENOMEM);
    }
    arena = (uint8_t *)base;
}

static void reset13(long target, int with_audio) {
    Key k = key13[0];
    for (int i = 1; i < keys && key13[i].frame <= target; ++i)
        k = key13[i];
    next_frame = k.frame;
    // Prime the MP2 synthesis filter before trimming to the target sample.
    long n = (target * TPF + trim) / MP2;
    if (n)
        --n;
    sample = n * MP2 - trim;
    vskip = k.bytes;
    askip = n * mp2bytes;
    int i = anchors - 1;
    while (i && (index13[i].video > vskip || (with_audio && index13[i].audio > askip)))
        --i;
    cursor13 = index13[i];
    vskip -= cursor13.video;
    if (with_audio)
        askip -= cursor13.audio;
    pos = end = 0;
    if (seek(input_fd, cursor13.file, 0) < 0)
        stop13(EIO);
    used = 0;
    frame = NULL;
    vbuf = plm_buffer_create_with_capacity(video_kib * 1024);
    abuf = with_audio ? plm_buffer_create_with_capacity(audio_kib * 1024) : NULL;
    plm_buffer_set_load_callback(vbuf, refill, NULL);
    if (abuf)
        plm_buffer_set_load_callback(abuf, refill, NULL);
    video = plm_video_create_with_buffer(vbuf, FALSE);
    if (plm_video_get_width(video) != vw || plm_video_get_height(video) != vh ||
        plm_video_get_framerate(video) != 24)
        stop13(EINVAL);
    plm_video_set_no_delay(video, TRUE);
    audio = abuf ? plm_audio_create_with_buffer(abuf, FALSE) : NULL;
    if (audio && plm_audio_get_samplerate(audio) != 48000)
        stop13(EINVAL);
    audio_eof = !audio;
}
static void picture(void) {
    long began = time_ms() - read_ms;
    frame = plm_video_decode(video);
    decode_ms += time_ms() - read_ms - began;
    if (!frame || frame->width != (unsigned)vw || frame->height != (unsigned)vh ||
        frame->y.width != (unsigned)((vw + 15) & ~15) ||
        frame->y.height != (unsigned)((vh + 15) & ~15) ||
        frame->cb.width * 2 != frame->y.width || frame->cr.width != frame->cb.width ||
        frame->cb.height * 2 != frame->y.height || frame->cr.height != frame->cb.height)
        stop13(EINVAL);
    ++next_frame;
    ++decoded;
}
static void sound_frame(long target) {
    int16_t pcm[MP2 * 2];
    long began = time_ms() - read_ms;
    plm_samples_t *a = plm_audio_decode(audio);
    if (!a || a->count != MP2)
        stop13(EINVAL);
    int skip = sample >= target ? 0 : min(MP2, target - sample);
    for (int j = skip * 2; j < MP2 * 2; ++j) {
        float v = a->interleaved[j] * 32768;
        pcm[j] = v < -32768 ? -32768 : v > 32767 ? 32767 : (int16_t)v;
    }
    decode_ms += time_ms() - read_ms - began;
    sample += MP2;
    if (skip < MP2 && pcm_write(pcm + 2 * skip, MP2 - skip) != MP2 - skip)
        stop13(EIO);
    if (sample + trim >= audio_size / mp2bytes * MP2) {
        audio_eof = 1;
        if (pcm_drain() < 0)
            stop13(EIO);
    }
}
