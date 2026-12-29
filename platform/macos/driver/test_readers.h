// SPDX-License-Identifier: AGPL-3.0-only
// Two independent client processes request and validate per-block markers.
// Only the parent calls the private AudioServerPlugIn interface. This is not
// a system HAL test and uses no public audio API or microphone permission.
#include <errno.h>
#include <fcntl.h>
#include <spawn.h>
#include <sys/socket.h>
#include <sys/wait.h>

extern char **environ;
enum { StepFrames = 480, Steps = 411, JoinAt = 71, LeaveAt = 348 };
typedef struct {
    int socket;
    AudioServerPlugInClientInfo info;
} Reader;

static void transfer(int socket, void *buffer, size_t size, bool send) {
    char *ptr = buffer;
    while (size) {
        ssize_t n = send ? write(socket, ptr, size) : read(socket, ptr, size);
        if (n < 0 && errno == EINTR)
            continue;
        assert(n > 0);
        size -= n;
        ptr += n;
    }
}
static float marker(uint64_t t) { return (float)((t * 479 + 11) % 8171 + 1) / 8192.f; }
static int readMarkers(bool second) {
    float buffer[StepFrames];
    for (int k = second ? JoinAt : 0; k < (second ? Steps : LeaveAt); k++) {
        for (int i = 0; i < StepFrames;) {
            int remaining = StepFrames - i;
            int want = second ? 127 : 256;
            if (want > remaining)
                want = remaining;
            transfer(STDIN_FILENO, &want, sizeof(want), true);
            transfer(STDIN_FILENO, buffer, sizeof(float) * want, false);
            for (int j = 0; j < want; j++) {
                float expected = (k >= 180 && k < 200) ? 0 : marker(k * StepFrames + i + j);
                assert(buffer[j] == expected);
            }
            i += want;
        }
    }
    return 0;
}
static Reader spawnReader(char *exe, int id, bool second) {
    int pair[2];
    assert(socketpair(AF_UNIX, SOCK_STREAM, 0, pair) == 0);
    assert(fcntl(pair[0], F_SETFD, FD_CLOEXEC) == 0);
    posix_spawn_file_actions_t file;
    ok(posix_spawn_file_actions_init(&file));
    ok(posix_spawn_file_actions_adddup2(&file, pair[1], STDIN_FILENO));
    ok(posix_spawn_file_actions_addclose(&file, pair[1]));
    char *args[] = {exe, second ? "--read-b" : "--read-a", NULL};
    Reader r = {pair[0], client(id, CFSTR("org.micmesh.testreader"))};
    ok(posix_spawn(&r.info.mProcessID, exe, &file, NULL, args, environ));
    ok(posix_spawn_file_actions_destroy(&file));
    close(pair[1]);
    ok((*d)->AddDeviceClient(d, MM_INPUT_DEVICE, &r.info));
    ok((*d)->StartIO(d, MM_INPUT_DEVICE, id));
    return r;
}
static void requestFrames(Reader r, UInt32 step) {
    float buffer[StepFrames];
    for (int i = 0; i < StepFrames;) {
        int size = 0;
        transfer(r.socket, &size, sizeof(size), false);
        assert(size > 0 && size <= StepFrames - i);
        io(r.info.mClientID, false, MM_LEAD + step * StepFrames + i, size, buffer);
        transfer(r.socket, buffer, sizeof(float) * size, true);
        i += size;
    }
}
static void reap(Reader r) {
    int result = 0;
    close(r.socket);
    assert(waitpid(r.info.mProcessID, &result, 0) == r.info.mProcessID);
    assert(WIFEXITED(result) && WEXITSTATUS(result) == 0);
    // Simulate abrupt process teardown without a paired StopIO.
    ok((*d)->RemoveDeviceClient(d, MM_INPUT_DEVICE, &r.info));
}
static void multiProcess(char *exe) {
    alarm(20);
    AudioServerPlugInClientInfo writer = client(20, MM_APP);
    ok((*d)->AddDeviceClient(d, MM_WRITER_DEVICE, &writer));
    ok((*d)->StartIO(d, MM_WRITER_DEVICE, 20));
    Reader a = spawnReader(exe, 21, false), b = {0};
    int epoch = property(MM_INPUT_DEVICE, MM_GENERATION);
    ok(gate(epoch, getpid()));
    if (geteuid() != 0) {
        AudioServerPlugInClientInfo other = client(23, CFSTR("other-user"));
        other.mProcessID = 1; // A process with a different effective uid.
        if ((*d)->AddDeviceClient(d, MM_INPUT_DEVICE, &other) == noErr) {
            assert((*d)->StartIO(d, MM_INPUT_DEVICE, 23) != noErr);
            ok((*d)->RemoveDeviceClient(d, MM_INPUT_DEVICE, &other));
        }
    }
    for (int k = 0; k < Steps; k++) {
        if (k == JoinAt) {
            b = spawnReader(exe, 22, true);
            assert(a.info.mProcessID != b.info.mProcessID);
        }
        if (k == LeaveAt)
            reap(a);
        if (k == 180)
            ok(gate(0, getpid()));
        if (k == 200)
            ok(gate(epoch, getpid()));
        assert(property(MM_INPUT_DEVICE, MM_REQUESTS) == 1 + (k >= JoinAt && k < LeaveAt));
        assert(property(MM_INPUT_DEVICE, MM_GENERATION) == epoch);
        float samples[StepFrames];
        for (int i = 0; i < StepFrames; i++)
            samples[i] = marker(k * StepFrames + i);
        io(20, true, k * StepFrames, StepFrames, samples);
        if (k < LeaveAt)
            requestFrames(a, k);
        if (k >= JoinAt)
            requestFrames(b, k);
    }
    reap(b);
    assert(!property(MM_INPUT_DEVICE, MM_REQUESTS));
    assert(!property(MM_WRITER_DEVICE, MM_GATE));
    ok((*d)->RemoveDeviceClient(d, MM_WRITER_DEVICE, &writer));
    alarm(0);
    puts("PASS: private host / two subprocesses with offset start and 127/256-frame requests / mute / "
         "abrupt removal");
}
