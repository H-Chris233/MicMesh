// Build the actual desktop output callback into this isolated test translation
// unit. No AudioUnit initialization, default route lookup or device access.
#include "../native/Sound.c"

static void drain(Feed *feed, float *buf, UInt32 n, UInt32 channels) {
    AudioBufferList list = {.mNumberBuffers = 1,
                            .mBuffers = {{.mNumberChannels = channels,
                                          .mDataByteSize = n * channels * sizeof(float),
                                          .mData = buf}}};
    ok(render(feed, NULL, NULL, 0, n, &list));
}
static void testFeed(void) {
    Feed *feed = calloc(1, sizeof(*feed));
    assert(feed);
    float marker[480], buf[960];
    for (int i = 0; i < 480; i++)
        marker[i] = (float)(i + 1) / 512;
    assert(mm_feed_write(feed, marker, 480));
    drain(feed, buf, 73, 2);
    for (int i = 0; i < 73; i++)
        assert(buf[2 * i] == marker[i] && buf[2 * i + 1] == marker[i]);
    drain(feed, buf, 480, 1);
    for (int i = 0; i < 480; i++)
        assert(buf[i] == (i < 407 ? marker[i + 73] : 0));
    assert(mm_feed_write(feed, marker, 480));
    mm_emergency(true);
    drain(feed, buf, 100, 1);
    for (int i = 0; i < 100; i++)
        assert(buf[i] == 0);
    assert(mm_feed_write(feed, marker, 480));
    mm_emergency(false);
    drain(feed, buf, 480, 1);
    for (int i = 0; i < 480; i++)
        assert(buf[i] == 0);
    assert(!mm_feed_write(feed, marker, BUF + 1));
    for (int k = 0; k < 120; k++) {
        assert(mm_feed_write(feed, marker, 480));
        drain(feed, buf, 480, 1);
        assert(!memcmp(buf, marker, sizeof(marker)));
    }
    assert(mm_feed_write(feed, marker, 480));
    atomic_fetch_add(&routeVersion[0], 1);
    drain(feed, buf, 480, 1);
    for (int i = 0; i < 480; i++)
        assert(buf[i] == 0);
    assert(!mm_feed_write(feed, marker, 1));
    free(feed);
    puts("PASS: production output callback / uneven blocks / stereo / underrun / emergency / stale "
         "route");
}
