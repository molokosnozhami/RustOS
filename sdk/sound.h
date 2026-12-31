#pragma once
#include "rustos.h"

// Frames, not bytes. One frame = int16_t left, int16_t right at 48 kHz.
// A short chunk occupies a whole descriptor (up to 2048 frames each).
typedef struct {
    uint64_t played, queued, free, underruns, overflows, resets, volume, paused;
} PcmStatus;
_Static_assert(sizeof(PcmStatus) == 64, "PCM status ABI");
static inline long pcm_query(void) { return call(SYS_PCM, PCM_QUERY, 0, 0, 0, 0); }
static inline long pcm_open(void) { return call(SYS_PCM, PCM_OPEN, 0, 0, 0, 0); }
static inline long pcm_write(const void *src, size_t frames) {
    return call(SYS_PCM, PCM_WRITE, (uintptr_t)src, frames, 0, 0);
}
static inline long pcm_pause(int paused) { return call(SYS_PCM, PCM_PAUSE, paused, 0, 0, 0); }
static inline long pcm_reset(void) { return call(SYS_PCM, PCM_RESET, 0, 0, 0, 0); }
static inline long pcm_volume(unsigned percent) {
    return call(SYS_PCM, PCM_VOLUME, percent, 0, 0, 0);
}
static inline long pcm_status(PcmStatus *s) {
    return call(SYS_PCM, PCM_STATUS, (uintptr_t)s, 0, 0, 0);
}
// Mark EOF; wait for WAIT_PCM before closing to play the last frame.
static inline long pcm_drain(void) { return call(SYS_PCM, PCM_DRAIN, 0, 0, 0, 0); }
static inline long pcm_close(void) { return call(SYS_PCM, PCM_CLOSE, 0, 0, 0, 0); }
