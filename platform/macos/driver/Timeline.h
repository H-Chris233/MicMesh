// SPDX-License-Identifier: AGPL-3.0-only
#pragma once
#include <limits.h>
#include <math.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

// Both endpoints use the same sample position. Readers do not consume slots.
// A writer publishes last, so wrapping, invalidation or an overlapping write
// produces a gap instead of a sample from a previous session.
enum { MM_RATE = 48000, MM_CAPACITY = 65536, MM_PERIOD = 16384, MM_LEAD = 1024 };
_Static_assert(ATOMIC_LLONG_LOCK_FREE == 2 && ATOMIC_INT_LOCK_FREE == 2,
               "MicMesh requires lock-free sample and sequence atomics");
typedef struct {
    _Atomic uint64_t sample;
    _Atomic uint64_t epoch;
    _Atomic uint32_t bits;
} MMFrame;
typedef struct {
    _Atomic uint64_t epoch;
    MMFrame slot[MM_CAPACITY];
} MMTimeline;

static inline void MMInvalidate(MMTimeline *bus) { atomic_fetch_add(&bus->epoch, 1); }

static inline void MMPublish(MMTimeline *bus, uint64_t epoch, uint64_t first, const float *source,
                             uint32_t count) {
    if (!epoch || count > MM_CAPACITY)
        return;
    for (uint32_t i = 0; i < count; i++) {
        MMFrame *p = &bus->slot[(first + i) % MM_CAPACITY];
        float value = isfinite(source[i]) ? fminf(1.f, fmaxf(-1.f, source[i])) : 0.f;
        uint32_t bits;
        memcpy(&bits, &value, sizeof(bits));
        atomic_store(&p->epoch, 0);
        atomic_store(&p->sample, first + i);
        atomic_store(&p->bits, bits);
        atomic_store(&p->epoch, epoch);
    }
}

static inline void MMRead(const MMTimeline *bus, uint64_t epoch, uint64_t first, float *dest,
                          uint32_t count) {
    for (uint32_t i = 0; i < count; i++) {
        const MMFrame *p = &bus->slot[(first + i) % MM_CAPACITY];
        dest[i] = 0;
        if (!epoch || atomic_load(&p->epoch) != epoch || atomic_load(&p->sample) != first + i)
            continue;
        uint32_t bits = atomic_load(&p->bits);
        if (atomic_load(&p->sample) == first + i && atomic_load(&p->epoch) == epoch) {
            memcpy(&dest[i], &bits, sizeof(bits));
        }
    }
    if (atomic_load(&bus->epoch) != epoch)
        memset(dest, 0, count * sizeof(float));
}
