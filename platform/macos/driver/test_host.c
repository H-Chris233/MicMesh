// Load the real bundle in a private host. This does not exercise the macOS HAL
// sandbox, install anything, change default devices or open a microphone.
#include "Protocol.h"
#include "Timeline.h"
#include <assert.h>
#include <dlfcn.h>
#include <stdio.h>
#include <unistd.h>

static AudioServerPlugInDriverRef d;
static OSStatus propertyChanged(AudioServerPlugInHostRef h, UInt32 dev, UInt32 count,
                        const AudioObjectPropertyAddress *a) {
    return noErr;
}
static AudioServerPlugInHostInterface host = {.PropertiesChanged = propertyChanged};
#define ok(action) assert((action) == noErr)

static AudioServerPlugInClientInfo client(UInt32 id, CFStringRef name) {
    return (AudioServerPlugInClientInfo){id, getpid(), true, name};
}
static int property(UInt32 id, UInt32 prop) {
    AudioObjectPropertyAddress a = {prop, kAudioObjectPropertyScopeGlobal, 0};
    CFNumberRef value = NULL;
    int n = -1;
    UInt32 written = 0;
    ok((*d)->GetPropertyData(d, id, getpid(), &a, 0, NULL, sizeof(value), &written, &value));
    assert(written == sizeof(value) && value && CFNumberGetValue(value, kCFNumberIntType, &n));
    CFRelease(value);
    return n;
}
static OSStatus gate(int v, pid_t pid) {
    AudioObjectPropertyAddress a = {MM_GATE, kAudioObjectPropertyScopeGlobal, 0};
    CFNumberRef number = CFNumberCreate(NULL, kCFNumberIntType, &v);
    OSStatus s = (*d)->SetPropertyData(d, MM_WRITER_DEVICE, pid, &a, 0, NULL, sizeof(number), &number);
    CFRelease(number);
    return s;
}
static void io(UInt32 client, bool write, uint64_t frame, UInt32 count, float *data) {
    AudioServerPlugInIOCycleInfo info = {0};
    info.mInputTime.mSampleTime = info.mOutputTime.mSampleTime = frame;
    UInt32 dev = write ? MM_WRITER_DEVICE : MM_INPUT_DEVICE;
    UInt32 op = write ? kAudioServerPlugInIOOperationWriteMix : kAudioServerPlugInIOOperationReadInput;
    ok((*d)->DoIOOperation(d, dev, dev + 1, client, op, count, &info, data, NULL));
}
#include "test_feed.h"
#include "test_readers.h"
int main(int argc, char **argv) {
    assert(argc == 2);
    if (!strcmp(argv[1], "--read-a")) return readMarkers(false);
    if (!strcmp(argv[1], "--read-b")) return readMarkers(true);
    void *module = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!module) {
        fprintf(stderr, "%s\n", dlerror());
        return 2;
    }
    void *(*factory)(CFAllocatorRef, CFUUIDRef) = dlsym(module, "MicMesh_Create");
    assert(factory);
    d = factory(NULL, kAudioServerPlugInTypeUUID);
    assert(d && *d);
    ok((*d)->Initialize(d, &host));
    assert(property(MM_INPUT_DEVICE, MM_VERSION) == MM_PROTOCOL);
    assert(property(MM_INPUT_DEVICE, MM_REQUESTS) == 0);
    AudioServerPlugInClientInfo a = client(1, CFSTR("consumer.a")), b = client(2, CFSTR("consumer.b")),
                                w = client(3, MM_APP);
    assert((*d)->AddDeviceClient(d, MM_WRITER_DEVICE, &a) != noErr);
    ok((*d)->AddDeviceClient(d, MM_INPUT_DEVICE, &a));
    ok((*d)->AddDeviceClient(d, MM_INPUT_DEVICE, &b));
    ok((*d)->AddDeviceClient(d, MM_WRITER_DEVICE, &w));
    ok((*d)->StartIO(d, MM_WRITER_DEVICE, 3));
    assert(property(MM_INPUT_DEVICE, MM_REQUESTS) == 0);
    assert(gate(1, getpid()) != noErr);
    ok((*d)->StartIO(d, MM_INPUT_DEVICE, 1));
    int generation = property(MM_INPUT_DEVICE, MM_GENERATION);
    assert(gate(1, 123) != noErr);
    ok(gate(1, getpid()));
    float source[480], first[480], second[480];
    for (int i = 0; i < 480; i++)
        source[i] = (float)(i + 1) / 512;
    uint64_t start = MM_CAPACITY - 81;
    io(3, true, start - MM_LEAD, 480, source);
    io(1, false, start, 480, first);
    assert(!memcmp(source, first, sizeof(first)));
    ok((*d)->StartIO(d, MM_INPUT_DEVICE, 2));
    assert(property(MM_INPUT_DEVICE, MM_REQUESTS) == 2);
    assert(property(MM_INPUT_DEVICE, MM_GENERATION) == generation);
    io(2, false, start, 127, second);
    io(2, false, start + 127, 353, second + 127);
    assert(!memcmp(source, second, sizeof(second)));
    ok((*d)->StopIO(d, MM_INPUT_DEVICE, 1));
    io(2, false, start, 480, second);
    assert(!memcmp(first, second, sizeof(first)));
    io(2, false, start + MM_CAPACITY, 480, second);
    for (int i = 0; i < 480; i++)
        assert(second[i] == 0);
    ok(gate(0, getpid()));
    ok(gate(1, getpid()));
    io(2, false, start, 480, second);
    for (int i = 0; i < 480; i++)
        assert(second[i] == 0);
    io(3, true, start - MM_LEAD, 480, source);
    ok((*d)->StopIO(d, MM_INPUT_DEVICE, 2));
    ok((*d)->StartIO(d, MM_INPUT_DEVICE, 1));
    assert(property(MM_INPUT_DEVICE, MM_GENERATION) != generation);
    assert(!property(MM_WRITER_DEVICE, MM_GATE));
    assert(gate(generation, getpid()) != noErr);
    assert(!property(MM_WRITER_DEVICE, MM_GATE));
    io(3, true, start - MM_LEAD, 480, source);
    int current = property(MM_INPUT_DEVICE, MM_GENERATION);
    ok(gate(current, getpid()));
    assert(property(MM_WRITER_DEVICE, MM_GATE) == current);
    io(1, false, start, 480, first);
    for (int i = 0; i < 480; i++)
        assert(first[i] == 0);
    io(3, true, start - MM_LEAD, 480, source);
    io(1, false, start, 480, first);
    assert(!memcmp(first, source, sizeof(first)));
    ok((*d)->RemoveDeviceClient(d, MM_WRITER_DEVICE, &w));
    io(1, false, start, 480, first);
    for (int i = 0; i < 480; i++)
        assert(first[i] == 0);
    ok((*d)->RemoveDeviceClient(d, MM_INPUT_DEVICE, &a));
    ok((*d)->RemoveDeviceClient(d, MM_INPUT_DEVICE, &b));
    assert(property(MM_INPUT_DEVICE, MM_REQUESTS) == 0);
    testFeed();
    multiProcess(argv[0]);
    puts("PASS: private host / writer identity / two readers / wrap / mute / stale handshake / reconnect / removal");
}
