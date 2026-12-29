// SPDX-License-Identifier: AGPL-3.0-only
// Compare wakeup error at the 10 ms cadence. No device or permission APIs.
#import <Foundation/Foundation.h>
#include <assert.h>
#import <mach/mach_time.h>
#include <pthread.h>
#include <time.h>
void *mm_deadline_create(void);
bool mm_deadline_wait(void *, uint64_t);
void mm_deadline_destroy(void *);

static double nsPerTick;
static uint64_t origin;
static size_t ticks;

static int compare(const void *a, const void *b) {
    double x = *(const double *)a, y = *(const double *)b;
    return (x > y) - (x < y);
}
static void *exercise(void *arg) {
    const bool active = arg != NULL;
    void *clock = active ? mm_deadline_create() : NULL;
    assert(!active || clock);
    double *latencies = calloc(ticks, sizeof(double));
    assert(latencies);
    size_t missed = 0, timeouts = 0, early = 0;
    for (size_t i = 0; i < ticks; i++) {
        uint64_t target = origin + (uint64_t)(((i + 1) * 1e7 + (active ? 1e6 : 0)) / nsPerTick);
        uint64_t before = mach_absolute_time();
        if (before < target) {
            uint64_t delta = (uint64_t)((target - before) * nsPerTick);
            if (active) {
                if (!mm_deadline_wait(clock, delta)) {
                    mm_deadline_destroy(clock);
                    clock = mm_deadline_create();
                    assert(clock);
                    ++timeouts;
                }
            } else {
                struct timespec relative = {.tv_nsec = (long)delta};
                nanosleep(&relative, NULL);
            }
        }
        double late = ((int64_t)mach_absolute_time() - (int64_t)target) * nsPerTick / 1e6;
        latencies[i] = late;
        missed += late > 10;
        early += late < -0.01;
    }
    mm_deadline_destroy(clock);
    qsort(latencies, ticks, sizeof(double), compare);
    printf("%s ticks=%zu wake_ms p50=%.3f p95=%.3f p99=%.3f max=%.3f over_10ms=%zu early=%zu "
           "timeouts=%zu\n",
           active ? "dispatch" : "nanosleep", ticks, latencies[ticks / 2], latencies[ticks * 95 / 100],
           latencies[ticks * 99 / 100], latencies[ticks - 1], missed, early, timeouts);
    free(latencies);
    return NULL;
}
int main(int argc, char **argv) {
    @autoreleasepool {
        int seconds = argc == 2 ? atoi(argv[1]) : 120;
        if (seconds < 1 || seconds > 86400)
            return 2;
        ticks = (size_t)seconds * 100;
        mach_timebase_info_data_t info;
        assert(mach_timebase_info(&info) == 0);
        nsPerTick = (double)info.numer / info.denom;
        origin = mach_absolute_time();
        pthread_t baseline, active;
        assert(!pthread_create(&baseline, NULL, exercise, NULL));
        assert(!pthread_create(&active, NULL, exercise, &active));
        pthread_join(baseline, NULL);
        pthread_join(active, NULL);
        return 0;
    }
}
