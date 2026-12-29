// SPDX-License-Identifier: AGPL-3.0-only
// Client side only. The server plug-in must never use the client HAL API.
#include "../driver/Protocol.h"
#include <AudioToolbox/AudioToolbox.h>
#include <CoreAudio/CoreAudio.h>
#include <math.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdlib.h>

static AudioDeviceID findUID(CFStringRef uid) {
    AudioObjectPropertyAddress addr = {kAudioHardwarePropertyTranslateUIDToDevice,
                                       kAudioObjectPropertyScopeGlobal, 0};
    AudioDeviceID dev = kAudioObjectUnknown;
    UInt32 size = sizeof(dev);
    if (!uid)
        return 0;
    OSStatus status =
        AudioObjectGetPropertyData(kAudioObjectSystemObject, &addr, sizeof(uid), &uid, &size, &dev);
    if (!status && size == sizeof(dev) && dev)
        return dev;
    if (!CFEqual(uid, MM_WRITER))
        return 0;
    // A hidden endpoint need not appear in the global device list.
    AudioObjectID plugin = 0;
    CFStringRef bundle = MM_PLUGIN;
    addr.mSelector = kAudioHardwarePropertyTranslateBundleIDToPlugIn;
    size = sizeof(plugin);
    if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &addr, sizeof(bundle), &bundle, &size,
                                   &plugin) ||
        !plugin || size != sizeof(plugin))
        return 0;
    addr.mSelector = kAudioPlugInPropertyTranslateUIDToDevice;
    size = sizeof(dev);
    return AudioObjectGetPropertyData(plugin, &addr, sizeof(uid), &uid, &size, &dev) ||
                   size != sizeof(dev)
               ? 0
               : dev;
}
static bool readValue(UInt32 id, UInt32 selector, UInt32 scope, void *out, UInt32 size) {
    AudioObjectPropertyAddress a = {selector, scope, 0};
    UInt32 got = size;
    return id && AudioObjectGetPropertyData(id, &a, 0, NULL, &got, out) == noErr && got == size;
}
static UInt32 number(UInt32 id, UInt32 selector) {
    UInt32 n = 0;
    readValue(id, selector, kAudioObjectPropertyScopeGlobal, &n, sizeof(n));
    return n;
}
uint32_t mm_transport(const char *uid) {
    CFStringRef u = CFStringCreateWithCString(NULL, uid, kCFStringEncodingUTF8);
    if (!u)
        return 0;
    UInt32 type = number(findUID(u), kAudioDevicePropertyTransportType);
    CFRelease(u);
    return type;
}
static int64_t customNumber(UInt32 id, UInt32 selector) {
    CFNumberRef n = NULL;
    if (!readValue(id, selector, kAudioObjectPropertyScopeGlobal, &n, sizeof(n)) || !n)
        return -1;
    int64_t v = -1;
    if (CFGetTypeID(n) == CFNumberGetTypeID())
        CFNumberGetValue(n, kCFNumberSInt64Type, &v);
    CFRelease(n);
    return v;
}
int64_t mm_demand(uint64_t *generation) {
    AudioDeviceID in = findUID(MM_INPUT);
    if (!in || customNumber(in, MM_VERSION) != MM_PROTOCOL)
        return -1;
    int64_t epoch = customNumber(in, MM_GENERATION);
    if (epoch < 0)
        return -1;
    int64_t requests = customNumber(in, MM_REQUESTS);
    if (requests > 0 && (!epoch || customNumber(in, MM_GENERATION) != epoch))
        return -1;
    *generation = (uint64_t)epoch;
    return requests;
}

static bool setGate(AudioDeviceID dev, int64_t value) {
    AudioObjectPropertyAddress a = {MM_GATE, kAudioObjectPropertyScopeGlobal, 0};
    CFNumberRef n = CFNumberCreate(NULL, kCFNumberSInt64Type, &value);
    if (!n)
        return false;
    OSStatus s = AudioObjectSetPropertyData(dev, &a, 0, NULL, sizeof(n), &n);
    CFRelease(n);
    return !s && customNumber(dev, MM_GATE) == value;
}

// Monitoring is pinned to the confirmed headphone endpoint. Never implicitly
// fall through to speakers, including when the default changes in place.
static AudioDeviceID headphones(void) {
    AudioDeviceID dev = number(kAudioObjectSystemObject, kAudioHardwarePropertyDefaultOutputDevice);
    if (!number(dev, kAudioDevicePropertyDeviceIsAlive))
        return 0;
    AudioStreamID stream = 0;
    if (!readValue(dev, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput, &stream,
                   sizeof(stream)))
        return 0;
    return number(stream, kAudioStreamPropertyTerminalType) == kAudioStreamTerminalTypeHeadphones ? dev
                                                                                                  : 0;
}
uint32_t mm_headphones(void) { return headphones(); }

enum { BUF = 16384 };
// Callbacks can outlive property-listener removal. Their context is static
// rather than a pointer into a disposed output unit.
static _Atomic uint64_t routeVersion[2];
static _Atomic bool emergency;
void mm_emergency(bool value) { atomic_store(&emergency, value); }
typedef struct {
    AudioUnit unit;
    AudioDeviceID dev;
    UInt32 monitor;
    _Atomic uint64_t produced, consumed;
    _Atomic bool invalid;
    uint64_t version;
    float samples[BUF];
} Feed;

static OSStatus render(void *ctx, AudioUnitRenderActionFlags *flags, const AudioTimeStamp *time,
                       UInt32 bus, UInt32 count, AudioBufferList *io) {
    Feed *f = ctx;
    uint64_t read = atomic_load_explicit(&f->consumed, memory_order_relaxed);
    uint64_t write = atomic_load_explicit(&f->produced, memory_order_acquire);
    bool discard = atomic_load(&emergency) || atomic_load(&f->invalid) ||
                   f->version != atomic_load(&routeVersion[f->monitor]);
    UInt32 ready = discard ? 0 : (UInt32)fmin(count, write - read);
    for (UInt32 j = 0; j < io->mNumberBuffers; j++) {
        AudioBuffer b = io->mBuffers[j];
        if (!b.mData || !b.mNumberChannels)
            continue;
        float *dst = b.mData;
        memset(dst, 0, b.mDataByteSize);
        size_t limit = b.mDataByteSize / sizeof(float) / b.mNumberChannels;
        for (UInt32 i = 0; i < ready && i < limit; i++) {
            float x = f->samples[(read + i) % BUF];
            for (UInt32 ch = 0; ch < b.mNumberChannels; ch++)
                dst[i * b.mNumberChannels + ch] = x;
        }
    }
    atomic_store_explicit(&f->consumed, discard ? write : read + ready, memory_order_release);
    return noErr;
}

static OSStatus changed(AudioObjectID object, UInt32 count, const AudioObjectPropertyAddress *addr,
                        void *ctx) {
    atomic_fetch_add((_Atomic uint64_t *)ctx, 1);
    return noErr;
}

static const AudioObjectPropertyAddress changes[] = {
    {kAudioDevicePropertyDeviceIsAlive, kAudioObjectPropertyScopeGlobal, 0},
    {kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal, 0},
    {kAudioDevicePropertyDataSource, kAudioObjectPropertyScopeOutput, 0},
    {kAudioDevicePropertyJackIsConnected, kAudioObjectPropertyScopeOutput, 0},
    {kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput, 0},
};
static const AudioObjectPropertyAddress defaultChanged = {kAudioHardwarePropertyDefaultOutputDevice,
                                                          kAudioObjectPropertyScopeGlobal, 0};

void mm_feed_close(Feed *f) {
    if (!f)
        return;
    atomic_store(&f->invalid, true);
#ifdef MM_VISUAL_TEST
    if (!f->unit) {
        free(f);
        return;
    }
#endif
    if (!f->monitor)
        setGate(f->dev, 0);
    AudioOutputUnitStop(f->unit);
    AudioUnitUninitialize(f->unit);
    AudioComponentInstanceDispose(f->unit);
    if (f->monitor)
        AudioObjectRemovePropertyListener(kAudioObjectSystemObject, &defaultChanged, changed,
                                          &routeVersion[f->monitor]);
    for (size_t i = 0; i < sizeof(changes) / sizeof(*changes); i++)
        AudioObjectRemovePropertyListener(f->dev, &changes[i], changed, &routeVersion[f->monitor]);
    free(f);
}

Feed *mm_feed_open(UInt32 requestedHeadphones, uint64_t request, double *rate) {
    const bool monitor = requestedHeadphones != 0;
    AudioDeviceID dev = monitor ? headphones() : findUID(MM_WRITER);
    if (!dev || (monitor ? requestedHeadphones != dev : customNumber(dev, MM_VERSION) != MM_PROTOCOL))
        return NULL;
    Float64 hz = 0;
    if (!readValue(dev, kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal, &hz,
                   sizeof(hz)) ||
        !(hz >= 8000 && hz <= 192000))
        return NULL;
    if (!monitor && (hz != 48000 || !request || request > INT64_MAX))
        return NULL;
    AudioComponentDescription desc = {kAudioUnitType_Output, kAudioUnitSubType_HALOutput,
                                      kAudioUnitManufacturer_Apple, 0, 0};
    AudioComponent component = AudioComponentFindNext(NULL, &desc);
    if (!component)
        return NULL;
    Feed *f = calloc(1, sizeof(*f));
    if (!f)
        return NULL;
    f->dev = dev;
    f->monitor = monitor;
    f->version = atomic_load(&routeVersion[monitor]);
    if (AudioComponentInstanceNew(component, &f->unit)) {
        free(f);
        return NULL;
    }
    AudioStreamBasicDescription format = MMFormat();
    format.mSampleRate = hz;
    if (monitor) {
        format.mChannelsPerFrame = 2;
        format.mBytesPerFrame = format.mBytesPerPacket = 8;
    }
    AURenderCallbackStruct cb = {render, f};
    if (AudioUnitSetProperty(f->unit, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0,
                             &dev, sizeof(dev)) ||
        AudioUnitSetProperty(f->unit, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, 0,
                             &format, sizeof(format)) ||
        AudioUnitSetProperty(f->unit, kAudioUnitProperty_SetRenderCallback, kAudioUnitScope_Input, 0,
                             &cb, sizeof(cb)) ||
        AudioUnitInitialize(f->unit)) {
        AudioComponentInstanceDispose(f->unit);
        free(f);
        return NULL;
    }
    for (size_t i = 0; i < sizeof(changes) / sizeof(*changes); i++)
        AudioObjectAddPropertyListener(dev, &changes[i], changed, &routeVersion[f->monitor]);
    if (monitor)
        AudioObjectAddPropertyListener(kAudioObjectSystemObject, &defaultChanged, changed,
                                       &routeVersion[f->monitor]);
    if ((monitor && dev != headphones()) || AudioOutputUnitStart(f->unit) ||
        (!monitor && !setGate(dev, (int64_t)request))) {
        mm_feed_close(f);
        return NULL;
    }
    *rate = hz;
    return f;
}
bool mm_feed_write(Feed *f, const float *src, uint32_t count) {
    if (!f || f->version != atomic_load(&routeVersion[f->monitor]) || atomic_load(&f->invalid) ||
        count > BUF)
        return false;
    if (atomic_load(&emergency))
        return true; // Silent without carrying a burst into the next session.
    uint64_t write = atomic_load_explicit(&f->produced, memory_order_relaxed);
    uint64_t read = atomic_load_explicit(&f->consumed, memory_order_acquire);
    if (write - read + count > BUF)
        return false;
    for (unsigned i = 0; i < count; i++)
        f->samples[(write + i) % BUF] = src[i];
    atomic_store_explicit(&f->produced, write + count, memory_order_release);
    return true;
}

// The test-only feed shares the production ring and callback. No HAL device.
#ifdef MM_VISUAL_TEST
Feed *mm_memory_feed(void) {
    Feed *f = calloc(1, sizeof(*f));
    if (f)
        f->version = atomic_load(&routeVersion[0]);
    return f;
}
bool mm_memory_pull(Feed *f, float *buffer, UInt32 count) {
    if (!f || f->unit || !buffer || count > BUF)
        return false;
    AudioBufferList data = {
        .mNumberBuffers = 1,
        .mBuffers = {{.mDataByteSize = count * sizeof(float), .mNumberChannels = 1, .mData = buffer}}};
    return render(f, NULL, NULL, 0, count, &data) == noErr;
}
#endif
