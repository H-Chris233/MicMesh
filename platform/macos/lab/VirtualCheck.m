// SPDX-License-Identifier: AGPL-3.0-only
// Isolated test Macs only. Not packaged with the app. Use the real writer
// implementation, a read-only Core Audio IOProc and a deterministic marker.
#include "../native/Sound.c"
#import <AVFoundation/AVFoundation.h>
#import <Foundation/Foundation.h>
#include <unistd.h>

typedef struct {
    uint64_t marks, gaps, errors, zeros, longest, mutes;
    int last;
} Stats;

static float marker(uint64_t frame) { return (float)(1 + frame % 509) / 16384.f; }
static void inspect(Stats *s, const float *data, size_t count) {
    for (size_t i = 0; i < count; i++) {
        float v = data[i];
        if (v == 0) {
            ++s->zeros;
            continue;
        }
        if (!isfinite(v) || v < 0 || v > 509.f / 16384.f) {
            s->errors++;
            continue;
        }
        int value = (int)lrintf(v * 16384);
        if (!value || marker(value - 1) != v)
            s->errors++;
        if (s->marks) {
            if (s->zeros >= 4800) {
                s->mutes++;
                if (s->zeros > s->longest)
                    s->longest = s->zeros;
            } else if (s->zeros || value != s->last % 509 + 1) {
                s->gaps++;
            }
        }
        s->last = value;
        s->marks++;
        s->zeros = 0;
    }
}
static OSStatus receive(AudioDeviceID id, const AudioTimeStamp *now, const AudioBufferList *input,
                        const AudioTimeStamp *time, AudioBufferList *output,
                        const AudioTimeStamp *unused, void *context) {
    Stats *s = context;
    if (!input || input->mNumberBuffers != 1 || input->mBuffers[0].mNumberChannels != 1 ||
        !input->mBuffers[0].mData || input->mBuffers[0].mDataByteSize % sizeof(float)) {
        s->errors++;
    } else {
        inspect(s, input->mBuffers[0].mData, input->mBuffers[0].mDataByteSize / sizeof(float));
    }
    return noErr;
}
static bool isVirtual(AudioDeviceID id, CFStringRef expected) {
    if (!id || number(id, kAudioDevicePropertyTransportType) != kAudioDeviceTransportTypeVirtual ||
        customNumber(id, MM_VERSION) != MM_PROTOCOL)
        return false;
    CFStringRef uid = NULL;
    if (!readValue(id, kAudioDevicePropertyDeviceUID, kAudioObjectPropertyScopeGlobal, &uid,
                   sizeof(uid)) ||
        !uid)
        return false;
    bool ok = CFEqual(uid, expected);
    CFRelease(uid);
    return ok;
}
static int listenOnly(AudioDeviceID input, unsigned int seconds) {
    AudioDeviceIOProcID callback = NULL;
    Stats stats = {0};
    if (AudioDeviceCreateIOProcID(input, receive, &stats, &callback))
        return 1;
    if (AudioDeviceStart(input, callback)) {
        AudioDeviceDestroyIOProcID(input, callback);
        return 1;
    }
    [NSThread sleepForTimeInterval:seconds];
    if (AudioDeviceStop(input, callback) || AudioDeviceDestroyIOProcID(input, callback))
        return 1;
    printf("reader pid=%d markers=%llu gaps=%llu invalid=%llu mute_samples=%llu trailing_zero=%llu\n",
           getpid(), stats.marks, stats.gaps, stats.errors, stats.longest, stats.zeros);
    return (stats.marks >= 48000 && !stats.errors && !stats.gaps && stats.mutes == 1 &&
            stats.longest >= 9600 && stats.zeros >= 9600)
               ? 0
               : 1;
}
static bool supply(Feed *feed, uint64_t generation, int ticks) {
    // Prefill two hops to tolerate different HAL callback sizes.
    NSTimeInterval start = NSProcessInfo.processInfo.systemUptime;
    for (int k = 0; k < ticks; k++) {
        uint64_t current = 0;
        if (mm_demand(&current) < 1 || current != generation)
            return false;
        float samples[480];
        for (int i = 0; i < 480; i++)
            samples[i] = marker(k * 480 + i);
        if (!mm_feed_write(feed, samples, 480))
            return false;
        double wait = start + (k - 1) * 0.01 - NSProcessInfo.processInfo.systemUptime;
        if (wait > 0)
            [NSThread sleepForTimeInterval:wait];
    }
    return true;
}
static int produce(void) {
    uint64_t generation = 0, current = 0;
    if (mm_demand(&generation) < 1)
        return 1;
    for (int k = 0; k < 2; k++) {
        if (mm_demand(&current) < 1 || current != generation)
            return 1;
        double rate = 0;
        Feed *feed = mm_feed_open(0, generation, &rate);
        if (!feed)
            return 1;
        bool ok = rate == 48000 && supply(feed, generation, 220);
        mm_feed_close(feed);
        if (!ok)
            return 1;
        if (k == 0)
            [NSThread sleepForTimeInterval:0.45];
    }
    return 0;
}
static int selfTest(void) {
    Stats stats = {0};
    float block[513] = {0};
    for (int i = 0; i < 513; i++)
        block[i] = marker(i);
    inspect(&stats, block, 127);
    inspect(&stats, block + 127, 386);
    if (stats.marks != 513 || stats.errors || stats.gaps)
        return 1;
    inspect(&stats, block + 3, 1);
    float zeros[4800] = {0};
    inspect(&stats, zeros, 4800);
    inspect(&stats, block, 1);
    float invalid[] = {NAN, 1., -0.2f};
    inspect(&stats, invalid, 3);
    if (stats.gaps != 1 || stats.mutes != 1 || stats.errors != 3)
        return 1;
    puts("PASS: local marker detector, gaps, invalid data and silence");
    return 0;
}
int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc != 2)
            return 2;
        const char *cmd = argv[1];
        if (!strcmp(cmd, "self-test"))
            return selfTest();
        AudioDeviceID input = findUID(MM_INPUT);
        AudioDeviceID output = findUID(MM_WRITER);
        if (!isVirtual(input, MM_INPUT) || !isVirtual(output, MM_WRITER) ||
            !number(output, kAudioDevicePropertyIsHidden)) {
            fputs("No compatible installed MicMesh pair. No audio opened.\n", stderr);
            return 3;
        }
        uint64_t generation = 0;
        int64_t requests = mm_demand(&generation);
        if (!strcmp(cmd, "preflight")) {
            printf("MicMesh protocol=%d demand=%lld generation=%llu\n", MM_PROTOCOL, requests,
                   generation);
            return (requests == 0 && !number(input, kAudioDevicePropertyDeviceIsRunning) &&
                    !number(output, kAudioDevicePropertyDeviceIsRunning))
                       ? 0
                       : 4;
        }
        if (strcmp(getenv("MICMESH_ISOLATED_LAB") ?: "", "virtual-only"))
            return 2;
        if (!strcmp(cmd, "authorize")) {
            if (requests != 0)
                return 4;
            if ([AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio] ==
                AVAuthorizationStatusNotDetermined) {
                [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio
                                         completionHandler:^(BOOL allowed) {
                                           exit(allowed ? 0 : 4);
                                         }];
                [[NSRunLoop currentRunLoop] run];
            }
            return [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio] ==
                           AVAuthorizationStatusAuthorized
                       ? 0
                       : 4;
        }
        if ([AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio] !=
            AVAuthorizationStatusAuthorized) {
            fputs("The lab process needs microphone permission for the virtual endpoint.\n", stderr);
            return 4;
        }
        if (!strcmp(cmd, "read-a"))
            return listenOnly(input, 8);
        if (!strcmp(cmd, "read-b"))
            return listenOnly(input, 6);
        if (!strcmp(cmd, "write"))
            return produce();
        return 2;
    }
}
