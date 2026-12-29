// SPDX-License-Identifier: AGPL-3.0-only
// Draw all icon representations directly at their destination resolution.
#import <AppKit/AppKit.h>

static NSColor *color(uint32_t rgb, CGFloat alpha) {
    return [NSColor colorWithSRGBRed:(rgb >> 16) / 255.
                               green:((rgb >> 8) & 255) / 255.
                                blue:(rgb & 255) / 255.
                               alpha:alpha];
}

static NSBezierPath *capsule(CGFloat x, CGFloat h, CGFloat width) {
    return [NSBezierPath bezierPathWithRoundedRect:NSMakeRect(x - width / 2, 512 - h / 2, width, h)
                                           xRadius:width / 2
                                           yRadius:width / 2];
}

static void draw(NSInteger pixels) {
    NSAffineTransform *scale = NSAffineTransform.transform;
    [scale scaleBy:pixels / 1024.];
    [scale concat];
    NSBezierPath *tile = [NSBezierPath bezierPathWithRoundedRect:NSMakeRect(100, 100, 824, 824)
                                                         xRadius:188
                                                         yRadius:188];
    [NSGraphicsContext saveGraphicsState];
    NSShadow *shadow = NSShadow.new;
    shadow.shadowOffset = NSMakeSize(0, -pixels / 90.);
    shadow.shadowBlurRadius = pixels / 56.;
    shadow.shadowColor = color(0x071119, .36);
    [shadow set];
    [color(0x102126, 1) setFill];
    [tile fill];
    [NSGraphicsContext restoreGraphicsState];

    NSGradient *background = [[NSGradient alloc]
        initWithColors:@[ color(0x0b151d, 1), color(0x14252a, 1), color(0x233f44, 1) ]];
    [background drawInBezierPath:tile angle:76];
    [color(0xe4fff7, .16) setStroke];
    tile.lineWidth = 3;
    [tile stroke];
    [tile addClip];
    NSGradient *light = [[NSGradient alloc] initWithStartingColor:color(0x23e9ad, .17)
                                                      endingColor:color(0x23e9ad, 0)];
    [light drawFromCenter:NSMakePoint(500, 532)
                   radius:50
                 toCenter:NSMakePoint(500, 532)
                   radius:421
                  options:NSGradientDrawsBeforeStartingLocation];
    if (pixels >= 64) {
        // A quiet set of concentric acoustic contours behind the bars.
        for (int i = 0; i < 7; i++) {
            CGFloat radius = 248 + i * 31;
            NSBezierPath *ring =
                [NSBezierPath bezierPathWithOvalInRect:NSMakeRect(512 - radius, 512 - radius,
                                                                  2 * radius, 2 * radius)];
            [color(0x88fbd6, .085 - i * .01) setStroke];
            ring.lineWidth = 2.6;
            [ring stroke];
        }
    }
    CGFloat levels[] = {156, 356, 236, 464, 184};
    NSGradient *mint = [[NSGradient alloc]
        initWithColors:@[ color(0x24c493, 1), color(0x62e9bb, 1), color(0xb2ffe6, 1) ]];
    for (int i = 0; i < 5; i++) {
        CGFloat x = 512 + (i - 2) * 122;
        CGFloat w = pixels <= 32 ? 82 : 78;
        NSBezierPath *bar = capsule(x, levels[i], w);
        [NSGraphicsContext saveGraphicsState];
        shadow.shadowColor = color(0x051c1a, .65);
        shadow.shadowOffset = NSMakeSize(0, -pixels / 80.);
        shadow.shadowBlurRadius = pixels / 60.;
        [shadow set];
        [color(0x0d967e, 1) setFill];
        [bar fill];
        [NSGraphicsContext restoreGraphicsState];
        [mint drawInBezierPath:bar angle:90];
        if (pixels > 64) {
            [color(0xdcfff8, .43) setStroke];
            bar.lineWidth = 2.8;
            [bar stroke];
        }
    }
}

int main(int argc, char **argv) {
    if (argc != 2)
        return 2;
    @autoreleasepool {
        for (NSInteger size = 16; size <= 512; size *= 2) {
            if (size == 64)
                continue;
            for (NSInteger multiple = 1; multiple <= 2; multiple++) {
                NSInteger px = size * multiple;
                NSBitmapImageRep *rep =
                    [[NSBitmapImageRep alloc] initWithBitmapDataPlanes:NULL
                                                            pixelsWide:px
                                                            pixelsHigh:px
                                                         bitsPerSample:8
                                                       samplesPerPixel:4
                                                              hasAlpha:YES
                                                              isPlanar:NO
                                                        colorSpaceName:NSDeviceRGBColorSpace
                                                           bytesPerRow:0
                                                          bitsPerPixel:0];
                [NSGraphicsContext saveGraphicsState];
                NSGraphicsContext.currentContext =
                    [NSGraphicsContext graphicsContextWithBitmapImageRep:rep];
                draw(px);
                [NSGraphicsContext restoreGraphicsState];
                NSString *name = [NSString stringWithFormat:@"icon_%ldx%ld%@.png", (long)size,
                                                            (long)size, multiple == 2 ? @"@2x" : @""];
                NSString *path = [@(argv[1]) stringByAppendingPathComponent:name];
                NSData *data = [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
                if (![data writeToFile:path atomically:YES])
                    return 1;
            }
        }
    }
    return 0;
}
