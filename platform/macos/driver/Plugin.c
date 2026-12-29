// SPDX-License-Identifier: AGPL-3.0-only
// One visible capture endpoint and one private, fixed-format writer endpoint.
// No audio client APIs are used in the plug-in process.
#include "Protocol.h"
#include "Timeline.h"
#include <CoreFoundation/CFPlugInCOM.h>
#include <Security/Security.h>
#include <mach/mach_time.h>
#include <pthread.h>
#include <stdlib.h>
#include <sys/sysctl.h>
#include <unistd.h>

static AudioServerPlugInDriverInterface table;
static AudioServerPlugInDriverInterface *interface = &table;
static _Atomic UInt32 refs = 1;
static AudioServerPlugInHostRef host;
static MMTimeline bus;
static UInt64 origin;
static double ticksPerSample;
static _Atomic UInt32 readers, writers;
static _Atomic uint64_t requestEpoch;
static _Atomic uint64_t gate;
static _Atomic uid_t readerUID;
static _Atomic bool active[2] = {true, true};

static bool device(UInt32 id) { return id == MM_INPUT_DEVICE || id == MM_WRITER_DEVICE; }
static bool stream(UInt32 id) { return id == MM_INPUT_STREAM || id == MM_WRITER_STREAM; }
static bool writer(UInt32 id) { return id == MM_WRITER_DEVICE || id == MM_WRITER_STREAM; }
static bool running(UInt32 id) {
    return writer(id) ? atomic_load(&writers) > 0 : atomic_load(&readers) > 0;
}
static bool valid(AudioServerPlugInDriverRef d) { return d == &interface; }

__attribute__((visibility("default"))) void *MicMesh_Create(CFAllocatorRef allocator, CFUUIDRef type) {
    if (!type || !CFEqual(type, kAudioServerPlugInTypeUUID))
        return NULL;
    return &interface;
}

static ULONG retain(void *d) { return d == &interface ? atomic_fetch_add(&refs, 1) + 1 : 0; }
static ULONG release(void *d) {
    if (d != &interface)
        return 0;
    UInt32 n = atomic_load(&refs);
    while (n && !atomic_compare_exchange_weak(&refs, &n, n - 1)) {
    }
    return n ? n - 1 : 0;
}
static HRESULT query(void *d, REFIID bytes, LPVOID *out) {
    if (d != &interface || !out)
        return E_POINTER;
    *out = NULL;
    CFUUIDRef type = CFUUIDCreateFromUUIDBytes(NULL, bytes);
    if (!type)
        return E_NOINTERFACE;
    bool ok = CFEqual(type, IUnknownUUID) || CFEqual(type, kAudioServerPlugInDriverInterfaceUUID);
    CFRelease(type);
    if (!ok)
        return E_NOINTERFACE;
    retain(d);
    *out = &interface;
    return S_OK;
}
static OSStatus initialize(AudioServerPlugInDriverRef d, AudioServerPlugInHostRef h) {
    if (!valid(d) || !h)
        return kAudioHardwareBadObjectError;
    host = h;
    mach_timebase_info_data_t scale;
    mach_timebase_info(&scale);
    ticksPerSample = 1e9 * (double)scale.denom / scale.numer / MM_RATE;
    origin = mach_absolute_time();
    MMInvalidate(&bus);
    return noErr;
}
static OSStatus createDevice(AudioServerPlugInDriverRef d, CFDictionaryRef a,
                             const AudioServerPlugInClientInfo *c, AudioObjectID *o) {
    return kAudioHardwareUnsupportedOperationError;
}
static OSStatus destroyDevice(AudioServerPlugInDriverRef d, AudioObjectID id) {
    return kAudioHardwareUnsupportedOperationError;
}
static OSStatus change(AudioServerPlugInDriverRef d, AudioObjectID id, UInt64 a, void *info) {
    return kAudioHardwareUnsupportedOperationError;
}

// HAL lifecycle mutations take a control lock. Audio callbacks never do.
// A program consumer and producer must belong to the same login user.
typedef struct Client {
    struct Client *next;
    UInt32 device, id, starts;
    pid_t pid;
    uid_t uid;
} Client;
static Client *clients;
static pthread_mutex_t control = PTHREAD_MUTEX_INITIALIZER;

static bool userFor(pid_t pid, uid_t *out) {
    if (pid <= 0)
        return false;
    if (pid == getpid()) {
        *out = geteuid();
        return true;
    }
    int mib[4] = {CTL_KERN, KERN_PROC, KERN_PROC_PID, pid};
    struct kinfo_proc proc = {0};
    size_t sz = sizeof(proc);
    if (sysctl(mib, 4, &proc, &sz, NULL, 0) != 0 || sz != sizeof(proc))
        return false;
    *out = proc.kp_eproc.e_ucred.cr_uid;
    return true;
}
static bool producerAllowed(const AudioServerPlugInClientInfo *c) {
    if (!c->mBundleID || !CFEqual(c->mBundleID, MM_APP))
        return false;
    SecCodeRef guest = NULL;
    SecRequirementRef check = NULL;
    CFNumberRef number = CFNumberCreate(NULL, kCFNumberIntType, &c->mProcessID);
    if (!number)
        return false;
    const void *keys[] = {kSecGuestAttributePid}, *values[] = {number};
    CFDictionaryRef attrs = CFDictionaryCreate(NULL, keys, values, 1, &kCFTypeDictionaryKeyCallBacks,
                                               &kCFTypeDictionaryValueCallBacks);
    CFRelease(number);
    if (!attrs)
        return false;
#ifdef MM_TEAM
    CFStringRef rule = CFSTR("anchor apple generic and identifier \"org.micmesh.desktop\" and "
                             "certificate leaf[subject.OU] = \"" MM_TEAM "\"");
#else
    CFStringRef rule = CFSTR("identifier \"org.micmesh.desktop\"");
#endif
    bool ok =
        SecCodeCopyGuestWithAttributes(NULL, attrs, kSecCSDefaultFlags, &guest) == errSecSuccess &&
        SecRequirementCreateWithString(rule, kSecCSDefaultFlags, &check) == errSecSuccess &&
        SecCodeCheckValidity(guest, kSecCSDefaultFlags, check) == errSecSuccess;
    if (guest)
        CFRelease(guest);
    if (check)
        CFRelease(check);
    CFRelease(attrs);
    return ok;
}

static Client *lookup(UInt32 dev, UInt32 id) {
    for (Client *c = clients; c; c = c->next)
        if (c->device == dev && c->id == id)
            return c;
    return NULL;
}
static OSStatus addClient(AudioServerPlugInDriverRef d, UInt32 dev,
                          const AudioServerPlugInClientInfo *info) {
    if (!valid(d) || !device(dev) || !info)
        return kAudioHardwareBadDeviceError;
    uid_t uid;
    if (!userFor(info->mProcessID, &uid) || (writer(dev) && !producerAllowed(info)))
        return kAudioHardwareIllegalOperationError;
    Client *c = calloc(1, sizeof(*c));
    if (!c)
        return kAudioHardwareUnspecifiedError;
    c->device = dev;
    c->id = info->mClientID;
    c->pid = info->mProcessID;
    c->uid = uid;
    pthread_mutex_lock(&control);
    if (lookup(dev, c->id)) {
        pthread_mutex_unlock(&control);
        free(c);
        return kAudioHardwareIllegalOperationError;
    }
    c->next = clients;
    clients = c;
    pthread_mutex_unlock(&control);
    return noErr;
}

static void notifyLifecycle(UInt32 dev, bool runningChanged) {
    if (!host) return;
    AudioObjectPropertyAddress changes[] = {
        {MM_REQUESTS, kAudioObjectPropertyScopeGlobal, 0},
        {MM_GENERATION, kAudioObjectPropertyScopeGlobal, 0},
        {kAudioDevicePropertyDeviceIsRunning, kAudioObjectPropertyScopeGlobal, 0}
    };
    if (!writer(dev))
        host->PropertiesChanged(host, dev, runningChanged ? 3 : 1, changes);
    else if (runningChanged)
        host->PropertiesChanged(host, dev, 1, changes + 2);
    // A reader boundary can revoke the gate of an existing writer too.
    if (runningChanged) {
        AudioObjectPropertyAddress gateProperty = {MM_GATE, kAudioObjectPropertyScopeGlobal, 0};
        host->PropertiesChanged(host, MM_WRITER_DEVICE, 1, &gateProperty);
    }
}
static void retire(Client *c, UInt32 n) {
    if (!n)
        return;
    c->starts -= n;
    _Atomic UInt32 *count = writer(c->device) ? &writers : &readers;
    if (atomic_fetch_sub(count, n) == n) {
        atomic_store(&gate, 0);
        MMInvalidate(&bus);
    }
}
static OSStatus removeClient(AudioServerPlugInDriverRef d, UInt32 dev,
                             const AudioServerPlugInClientInfo *info) {
    if (!valid(d) || !device(dev) || !info)
        return kAudioHardwareBadDeviceError;
    pthread_mutex_lock(&control);
    Client **p = &clients;
    while (*p && ((*p)->id != info->mClientID || (*p)->device != dev))
        p = &(*p)->next;
    Client *old = *p;
    if (!old) {
        pthread_mutex_unlock(&control);
        return kAudioHardwareIllegalOperationError;
    }
    bool before = running(dev);
    retire(old, old->starts);
    *p = old->next;
    pthread_mutex_unlock(&control);
    free(old);
    notifyLifecycle(dev, before != running(dev));
    return noErr;
}
static OSStatus runIO(AudioServerPlugInDriverRef d, UInt32 dev, UInt32 id, bool opening) {
    if (!valid(d) || !device(dev))
        return kAudioHardwareBadDeviceError;
    pthread_mutex_lock(&control);
    Client *c = lookup(dev, id);
    OSStatus result = kAudioHardwareIllegalOperationError;
    bool before = running(dev);
    if (!c)
        goto end;
    if (opening) {
        for (Client *other = clients; other; other = other->next) {
            if (!other->starts)
                continue;
            if (other->uid != c->uid || (writer(dev) && writer(other->device) && other != c))
                goto end;
        }
        if (!before) {
            atomic_store(&gate, 0);
            MMInvalidate(&bus);
            if (!writer(dev)) {
                atomic_store(&readerUID, c->uid);
                atomic_fetch_add(&requestEpoch, 1);
            }
        }
        c->starts++;
        if (writer(dev))
            atomic_fetch_add(&writers, 1);
        else
            atomic_fetch_add(&readers, 1);
    } else {
        if (!c->starts)
            goto end;
        retire(c, 1);
    }
    result = noErr;
end:
    pthread_mutex_unlock(&control);
    if (result == noErr)
        notifyLifecycle(dev, before != running(dev));
    return result;
}
static OSStatus startIO(AudioServerPlugInDriverRef d, UInt32 dev, UInt32 id) {
    return runIO(d, dev, id, true);
}
static OSStatus stopIO(AudioServerPlugInDriverRef d, UInt32 dev, UInt32 id) {
    return runIO(d, dev, id, false);
}

static OSStatus zeroStamp(AudioServerPlugInDriverRef d, UInt32 dev, UInt32 client, Float64 *sample,
                          UInt64 *time, UInt64 *seed) {
    if (!valid(d) || !device(dev) || !sample || !time || !seed)
        return kAudioHardwareBadDeviceError;
    UInt64 delta = mach_absolute_time() - origin;
    UInt64 period = (UInt64)((double)delta / (ticksPerSample * MM_PERIOD));
    *sample = (double)period * MM_PERIOD;
    *time = origin + (UInt64)(*sample * ticksPerSample);
    *seed = 1;
    return noErr;
}

static bool relevant(UInt32 dev, UInt32 scope) {
    return scope == kAudioObjectPropertyScopeGlobal ||
           (writer(dev) ? scope == kAudioObjectPropertyScopeOutput
                        : scope == kAudioObjectPropertyScopeInput);
}
static UInt32 sizeOf(UInt32 id, const AudioObjectPropertyAddress *a) {
    if (!a || a->mElement != kAudioObjectPropertyElementMain ||
        (!device(id) && !stream(id) && id != MM_ROOT))
        return 0;
    switch (a->mSelector) {
    case kAudioObjectPropertyBaseClass:
    case kAudioObjectPropertyClass:
    case kAudioObjectPropertyOwner:
        return sizeof(UInt32);
    case kAudioObjectPropertyManufacturer:
    case kAudioObjectPropertyName:
        return sizeof(CFStringRef);
    case kAudioObjectPropertyOwnedObjects:
        return id == MM_ROOT                           ? 2 * sizeof(UInt32)
               : device(id) && relevant(id, a->mScope) ? sizeof(UInt32)
                                                       : 0;
    }
    if (id == MM_ROOT) {
        switch (a->mSelector) {
        case kAudioPlugInPropertyBundleID:
            return sizeof(CFStringRef);
        case kAudioPlugInPropertyDeviceList:
            return 2 * sizeof(UInt32);
        case kAudioPlugInPropertyTranslateUIDToDevice:
            return sizeof(UInt32);
        }
    } else if (device(id)) {
        switch (a->mSelector) {
        case kAudioDevicePropertyDeviceUID:
        case kAudioDevicePropertyModelUID:
            return sizeof(CFStringRef);
        case kAudioDevicePropertyDeviceCanBeDefaultDevice:
        case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice:
        case kAudioDevicePropertyTransportType:
        case kAudioDevicePropertyDeviceIsAlive:
        case kAudioDevicePropertyDeviceIsRunning:
        case kAudioDevicePropertyClockDomain:
        case kAudioDevicePropertyIsHidden:
        case kAudioDevicePropertyLatency:
        case kAudioDevicePropertySafetyOffset:
        case kAudioDevicePropertyRelatedDevices:
        case kAudioDevicePropertyZeroTimeStampPeriod:
        case kAudioDevicePropertyClockIsStable:
        case kAudioDevicePropertyClockAlgorithm:
            return sizeof(UInt32);
        case kAudioDevicePropertyStreams:
            return relevant(id, a->mScope) ? sizeof(UInt32) : 0;
        case kAudioDevicePropertyNominalSampleRate:
            return sizeof(Float64);
        case kAudioDevicePropertyAvailableNominalSampleRates:
            return sizeof(AudioValueRange);
        case kAudioObjectPropertyCustomPropertyInfoList:
            return (writer(id) ? 2 : 3) * sizeof(AudioServerPlugInCustomPropertyInfo);
        case MM_GENERATION:
        case MM_REQUESTS:
            return writer(id) ? 0 : sizeof(CFNumberRef);
        case MM_GATE:
            return writer(id) ? sizeof(CFNumberRef) : 0;
        case MM_VERSION:
            return sizeof(CFNumberRef);
        }
    } else {
        switch (a->mSelector) {
        case kAudioStreamPropertyIsActive:
        case kAudioStreamPropertyDirection:
        case kAudioStreamPropertyTerminalType:
        case kAudioStreamPropertyStartingChannel:
        case kAudioStreamPropertyLatency:
            return sizeof(UInt32);
        case kAudioStreamPropertyVirtualFormat:
        case kAudioStreamPropertyPhysicalFormat:
            return sizeof(AudioStreamBasicDescription);
        case kAudioStreamPropertyAvailableVirtualFormats:
        case kAudioStreamPropertyAvailablePhysicalFormats:
            return sizeof(AudioStreamRangedDescription);
        }
    }
    return 0;
}

static bool emptyList(UInt32 id, const AudioObjectPropertyAddress *a) {
    if (!a || a->mElement != 0)
        return false;
    return ((stream(id) || device(id)) && a->mSelector == kAudioObjectPropertyOwnedObjects) ||
           (device(id) && (a->mSelector == kAudioObjectPropertyControlList ||
                           a->mSelector == kAudioDevicePropertyStreams)) ||
           (id == MM_ROOT && (a->mSelector == kAudioPlugInPropertyBoxList ||
                              a->mSelector == kAudioPlugInPropertyClockDeviceList));
}
static Boolean has(AudioServerPlugInDriverRef d, UInt32 id, pid_t pid,
                   const AudioObjectPropertyAddress *a) {
    return valid(d) && (sizeOf(id, a) > 0 || emptyList(id, a));
}
static OSStatus settable(AudioServerPlugInDriverRef d, UInt32 id, pid_t pid,
                         const AudioObjectPropertyAddress *a, Boolean *out) {
    if (!out || !has(d, id, pid, a))
        return kAudioHardwareUnknownPropertyError;
    *out = a->mSelector == MM_GATE || a->mSelector == kAudioStreamPropertyIsActive ||
           a->mSelector == kAudioDevicePropertyNominalSampleRate ||
           a->mSelector == kAudioStreamPropertyPhysicalFormat ||
           a->mSelector == kAudioStreamPropertyVirtualFormat;
    return noErr;
}
static OSStatus getSize(AudioServerPlugInDriverRef d, UInt32 id, pid_t pid,
                        const AudioObjectPropertyAddress *a, UInt32 qsize, const void *q, UInt32 *out) {
    if (!out || !has(d, id, pid, a))
        return kAudioHardwareUnknownPropertyError;
    *out = sizeOf(id, a);
    return noErr;
}

static OSStatus getData(AudioServerPlugInDriverRef d, UInt32 id, pid_t pid,
                        const AudioObjectPropertyAddress *a, UInt32 qsize, const void *q, UInt32 cap,
                        UInt32 *written, void *data) {
    if (!written || !has(d, id, pid, a))
        return kAudioHardwareUnknownPropertyError;
    *written = 0;
    const UInt32 size = sizeOf(id, a);
    if (!size)
        return noErr;
    if (!data || cap < size)
        return kAudioHardwareBadPropertySizeError;
    bool w = writer(id);
    UInt32 val = 0;
    CFStringRef str = NULL;
    switch (a->mSelector) {
    case kAudioObjectPropertyBaseClass:
        val = kAudioObjectClassID;
        break;
    case kAudioObjectPropertyClass:
        val = id == MM_ROOT ? kAudioPlugInClassID
              : device(id)  ? kAudioDeviceClassID
                            : kAudioStreamClassID;
        break;
    case kAudioObjectPropertyOwner:
        val = id == MM_ROOT ? kAudioObjectUnknown : device(id) ? MM_ROOT : id - 1;
        break;
    case kAudioObjectPropertyManufacturer:
        str = CFSTR("MicMesh");
        break;
    case kAudioObjectPropertyName:
        str = w ? CFSTR("MicMesh Engine Feed") : CFSTR("MicMesh");
        break;
    case kAudioPlugInPropertyBundleID:
        str = MM_PLUGIN;
        break;
    case kAudioObjectPropertyOwnedObjects:
    case kAudioPlugInPropertyDeviceList:
        if (id == MM_ROOT) {
            UInt32 devices[] = {MM_INPUT_DEVICE, MM_WRITER_DEVICE};
            memcpy(data, devices, sizeof(devices));
            *written = sizeof(devices);
            return noErr;
        }
        val = id + 1;
        break;
    case kAudioPlugInPropertyTranslateUIDToDevice: {
        if (!q || qsize != sizeof(CFStringRef))
            return kAudioHardwareBadPropertySizeError;
        CFStringRef uid = *(const CFStringRef *)q;
        val = uid && CFEqual(uid, MM_INPUT)    ? MM_INPUT_DEVICE
              : uid && CFEqual(uid, MM_WRITER) ? MM_WRITER_DEVICE
                                               : kAudioObjectUnknown;
        break;
    }
    case kAudioDevicePropertyDeviceUID:
        str = w ? MM_WRITER : MM_INPUT;
        break;
    case kAudioDevicePropertyModelUID:
        str = CFSTR("org.micmesh.audio.model");
        break;
    case kAudioDevicePropertyDeviceCanBeDefaultDevice:
        val = !w && relevant(id, a->mScope);
        break;
    case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice:
        val = 0;
        break;
    case kAudioDevicePropertyTransportType:
        val = kAudioDeviceTransportTypeVirtual;
        break;
    case kAudioDevicePropertyDeviceIsAlive:
    case kAudioDevicePropertyClockIsStable:
        val = 1;
        break;
    case kAudioDevicePropertyDeviceIsRunning:
        val = running(id);
        break;
    case kAudioDevicePropertyClockDomain:
        val = 'McMs';
        break;
    case kAudioDevicePropertyClockAlgorithm:
        val = kAudioDeviceClockAlgorithmRaw;
        break;
    case kAudioDevicePropertyIsHidden:
        val = w;
        break;
    case kAudioDevicePropertyLatency:
        val = id == MM_INPUT_DEVICE ? MM_LEAD : 0;
        break;
    case kAudioDevicePropertySafetyOffset:
        val = 0;
        break;
    case kAudioDevicePropertyRelatedDevices:
        val = id;
        break;
    case kAudioDevicePropertyZeroTimeStampPeriod:
        val = MM_PERIOD;
        break;
    case kAudioDevicePropertyStreams:
        val = id + 1;
        break;
    case kAudioDevicePropertyNominalSampleRate:
        *(Float64 *)data = MM_RATE;
        *written = size;
        return noErr;
    case kAudioDevicePropertyAvailableNominalSampleRates:
        *(AudioValueRange *)data = (AudioValueRange){MM_RATE, MM_RATE};
        *written = size;
        return noErr;
    case kAudioObjectPropertyCustomPropertyInfoList: {
        AudioServerPlugInCustomPropertyInfo props[] = {
            {w ? MM_GATE : MM_REQUESTS, kAudioServerPlugInCustomPropertyDataTypeCFPropertyList, 0},
            {MM_VERSION, kAudioServerPlugInCustomPropertyDataTypeCFPropertyList, 0},
            {MM_GENERATION, kAudioServerPlugInCustomPropertyDataTypeCFPropertyList, 0}};
        memcpy(data, props, size);
        *written = size;
        return noErr;
    }
    case MM_GATE:
    case MM_VERSION:
    case MM_GENERATION:
    case MM_REQUESTS: {
        int64_t value = a->mSelector == MM_GENERATION ? atomic_load(&requestEpoch)
                        : a->mSelector == MM_VERSION  ? MM_PROTOCOL
                        : a->mSelector == MM_GATE     ? atomic_load(&gate)
                                                      : atomic_load(&readers);
        if (a->mSelector == MM_REQUESTS && value != 0) {
            // A different login's request must not activate this user's microphones.
            uid_t caller;
            if (!userFor(pid, &caller) || caller != atomic_load(&readerUID))
                value = 0;
        }
        *(CFNumberRef *)data = CFNumberCreate(NULL, kCFNumberSInt64Type, &value);
        *written = size;
        return noErr;
    }
    case kAudioStreamPropertyIsActive:
        val = atomic_load(&active[w]);
        break;
    case kAudioStreamPropertyDirection:
        val = !w;
        break;
    case kAudioStreamPropertyTerminalType:
        val = w ? kAudioStreamTerminalTypeSpeaker : kAudioStreamTerminalTypeMicrophone;
        break;
    case kAudioStreamPropertyStartingChannel:
        val = 1;
        break;
    case kAudioStreamPropertyVirtualFormat:
    case kAudioStreamPropertyPhysicalFormat:
        *(AudioStreamBasicDescription *)data = MMFormat();
        *written = size;
        return noErr;
    case kAudioStreamPropertyAvailableVirtualFormats:
    case kAudioStreamPropertyAvailablePhysicalFormats:
        *(AudioStreamRangedDescription *)data =
            (AudioStreamRangedDescription){MMFormat(), {MM_RATE, MM_RATE}};
        *written = size;
        return noErr;
    default:
        return kAudioHardwareUnknownPropertyError;
    }
    if (str)
        *(CFStringRef *)data = CFRetain(str);
    else
        *(UInt32 *)data = val;
    *written = size;
    return noErr;
}

static OSStatus setData(AudioServerPlugInDriverRef d, UInt32 id, pid_t pid,
                        const AudioObjectPropertyAddress *a, UInt32 qsize, const void *q, UInt32 size,
                        const void *data) {
    Boolean writable = false;
    if (settable(d, id, pid, a, &writable) || !writable)
        return kAudioHardwareIllegalOperationError;
    if (!data || size != sizeOf(id, a))
        return kAudioHardwareBadPropertySizeError;
    switch (a->mSelector) {
    case kAudioDevicePropertyNominalSampleRate:
        return *(const Float64 *)data == MM_RATE ? noErr : kAudioHardwareUnsupportedOperationError;
    case kAudioStreamPropertyVirtualFormat:
    case kAudioStreamPropertyPhysicalFormat: {
        AudioStreamBasicDescription expected = MMFormat();
        return !memcmp(data, &expected, sizeof(expected)) ? noErr : kAudioDeviceUnsupportedFormatError;
    }
    case kAudioStreamPropertyIsActive:
        if (atomic_exchange(&active[writer(id)], *(const UInt32 *)data != 0) !=
            (*(const UInt32 *)data != 0)) {
            MMInvalidate(&bus);
            if (host)
                host->PropertiesChanged(host, id, 1, a);
        }
        return noErr;
    case MM_GATE: {
        CFNumberRef v = *(const CFNumberRef *)data;
        int64_t instruction = 0;
        if (!v || CFGetTypeID(v) != CFNumberGetTypeID() ||
            !CFNumberGetValue(v, kCFNumberSInt64Type, &instruction) || instruction < 0)
            return kAudioHardwareIllegalOperationError;
        OSStatus result = kAudioHardwareIllegalOperationError;
        pthread_mutex_lock(&control);
        for (Client *c = clients; c; c = c->next) {
            if (c->pid == pid && writer(c->device) && c->starts) {
                atomic_store(&gate, 0);
                MMInvalidate(&bus);
                // The last consumer may have closed and another one opened
                // while the desktop process was starting its audio unit.
                if (instruction && atomic_load(&readers) > 0 &&
                    (uint64_t)instruction == atomic_load(&requestEpoch))
                    atomic_store(&gate, (uint64_t)instruction);
                result =
                    instruction && !atomic_load(&gate) ? kAudioHardwareIllegalOperationError : noErr;
                break;
            }
        }
        pthread_mutex_unlock(&control);
        if (host && result == noErr)
            host->PropertiesChanged(host, id, 1, a);
        return result;
    }
    default:
        return kAudioHardwareUnknownPropertyError;
    }
}

static OSStatus willDo(AudioServerPlugInDriverRef d, UInt32 dev, UInt32 client, UInt32 op, Boolean *yes,
                       Boolean *inPlace) {
    if (!valid(d) || !device(dev) || !yes || !inPlace)
        return kAudioHardwareBadDeviceError;
    *yes = op == (writer(dev) ? kAudioServerPlugInIOOperationWriteMix
                              : kAudioServerPlugInIOOperationReadInput);
    *inPlace = true;
    return noErr;
}
static OSStatus edge(AudioServerPlugInDriverRef d, UInt32 dev, UInt32 client, UInt32 op, UInt32 n,
                     const AudioServerPlugInIOCycleInfo *info) {
    return valid(d) && device(dev) ? noErr : kAudioHardwareBadDeviceError;
}
static OSStatus perform(AudioServerPlugInDriverRef d, UInt32 dev, UInt32 channel, UInt32 client,
                        UInt32 op, UInt32 count, const AudioServerPlugInIOCycleInfo *info, void *data,
                        void *aux) {
    if (!valid(d) || !device(dev) || channel != dev + 1 || !data || !info)
        return kAudioHardwareBadDeviceError;
    const bool w = writer(dev);
    if (op != (w ? kAudioServerPlugInIOOperationWriteMix : kAudioServerPlugInIOOperationReadInput))
        return kAudioHardwareUnsupportedOperationError;
    const double position = w ? info->mOutputTime.mSampleTime : info->mInputTime.mSampleTime;
    const uint64_t epoch = atomic_load(&bus.epoch);
    if (!atomic_load(&gate) || !atomic_load(&active[0]) || !atomic_load(&active[1]) ||
        !atomic_load(&writers) || !atomic_load(&readers) || count > MM_CAPACITY ||
        !isfinite(position) || position < 0 || position >= (double)INT64_MAX) {
        if (!w)
            memset(data, 0, sizeof(float) * count);
        return noErr;
    }
    uint64_t first = (uint64_t)position;
    if (w)
        MMPublish(&bus, epoch, first + MM_LEAD, data, count);
    else
        MMRead(&bus, epoch, first, data, count);
    return noErr;
}

static AudioServerPlugInDriverInterface table = {.QueryInterface = query,
                                                 .AddRef = retain,
                                                 .Release = release,
                                                 .Initialize = initialize,
                                                 .CreateDevice = createDevice,
                                                 .DestroyDevice = destroyDevice,
                                                 .AddDeviceClient = addClient,
                                                 .RemoveDeviceClient = removeClient,
                                                 .PerformDeviceConfigurationChange = change,
                                                 .AbortDeviceConfigurationChange = change,
                                                 .HasProperty = has,
                                                 .IsPropertySettable = settable,
                                                 .GetPropertyDataSize = getSize,
                                                 .GetPropertyData = getData,
                                                 .SetPropertyData = setData,
                                                 .StartIO = startIO,
                                                 .StopIO = stopIO,
                                                 .GetZeroTimeStamp = zeroStamp,
                                                 .WillDoIOOperation = willDo,
                                                 .BeginIOOperation = edge,
                                                 .DoIOOperation = perform,
                                                 .EndIOOperation = edge};
