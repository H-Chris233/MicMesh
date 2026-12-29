// SPDX-License-Identifier: AGPL-3.0-only
// The worker thread sleeps here. Audio callbacks and the GPUI thread never wait.
#import <Foundation/Foundation.h>
#import <dispatch/dispatch.h>

@interface MicMeshDeadline : NSObject
@property(nonatomic, strong) dispatch_source_t timer;
@property(nonatomic, strong) dispatch_semaphore_t fired;
@end

@implementation MicMeshDeadline
- (void)dealloc {
    if (_timer)
        dispatch_source_cancel(_timer);
}
@end

void *mm_deadline_create(void) {
    @autoreleasepool {
        dispatch_queue_t queue = dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0);
        dispatch_source_t source =
            dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, DISPATCH_TIMER_STRICT, queue);
        if (!source)
            return NULL;
        dispatch_semaphore_t fired = dispatch_semaphore_create(0);
        MicMeshDeadline *clock = [MicMeshDeadline new];
        clock.timer = source;
        clock.fired = fired;
        // The event handler retains only the semaphore. A cancellation
        // racing with a final event cannot access a freed clock.
        dispatch_source_set_event_handler(source, ^{
          dispatch_semaphore_signal(fired);
        });
        dispatch_activate(source);
        return (__bridge_retained void *)clock;
    }
}

bool mm_deadline_wait(void *ptr, uint64_t ns) {
    if (!ptr || ns > NSEC_PER_SEC)
        return false;
    MicMeshDeadline *clock = (__bridge MicMeshDeadline *)ptr;
    dispatch_time_t deadline = dispatch_time(DISPATCH_TIME_NOW, (int64_t)ns);
    // A one-shot does not accumulate catch-up events while the owner is
    // reconfiguring devices. The Rust session keeps the absolute timebase.
    dispatch_source_set_timer(clock.timer, deadline, DISPATCH_TIME_FOREVER, 0);
    return !dispatch_semaphore_wait(clock.fired, dispatch_time(deadline, 25 * NSEC_PER_MSEC));
}

void mm_deadline_destroy(void *ptr) {
    if (ptr)
        CFBridgingRelease(ptr);
}
