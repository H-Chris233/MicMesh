// SPDX-License-Identifier: AGPL-3.0-only
#pragma once

#include <CoreAudio/AudioServerPlugIn.h>
#define MM_INPUT CFSTR("org.micmesh.audio.input")
#define MM_WRITER CFSTR("org.micmesh.audio.writer")
#define MM_APP CFSTR("org.micmesh.desktop")
#define MM_PLUGIN CFSTR("org.micmesh.audio.driver")

enum {
    MM_ROOT = kAudioObjectPlugInObject,
    MM_INPUT_DEVICE = 2,
    MM_INPUT_STREAM = 3,
    MM_WRITER_DEVICE = 4,
    MM_WRITER_STREAM = 5,
    // CFNumber properties. Only the visible endpoint contributes to demand.
    MM_REQUESTS = 'mmrq',
    MM_GENERATION = 'mmgn',
    MM_GATE = 'mmgt',
    MM_VERSION = 'mmvr',
    // Gate writes carry the first-reader generation. Zero always closes.
    MM_PROTOCOL = 2
};
static inline AudioStreamBasicDescription MMFormat(void) {
    return (AudioStreamBasicDescription){.mSampleRate = 48000,
                                         .mFormatID = kAudioFormatLinearPCM,
                                         .mFormatFlags = kAudioFormatFlagsNativeFloatPacked,
                                         .mBytesPerPacket = 4,
                                         .mFramesPerPacket = 1,
                                         .mBytesPerFrame = 4,
                                         .mChannelsPerFrame = 1,
                                         .mBitsPerChannel = 32};
}
