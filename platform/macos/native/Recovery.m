// SPDX-License-Identifier: AGPL-3.0-only
// Administrative recovery. No wildcard removals, no audio-service restart.
// Development builds cannot target the live system.
#import <Foundation/Foundation.h>
#import <Security/Security.h>
#import <sys/stat.h>
#import <unistd.h>

static NSFileManager *fs;
static NSString *root, *vault;
static NSArray<NSString *> *components, *identifiers;

static NSString *join(NSString *base, NSString *relative) {
    return [base stringByAppendingPathComponent:relative];
}
static BOOL present(NSString *path) {
    struct stat st;
    if (!lstat(path.fileSystemRepresentation, &st))
        return YES;
    return errno != ENOENT;
}
static BOOL folder(NSString *path, BOOL private) {
    struct stat st;
    if (lstat(path.fileSystemRepresentation, &st) || !S_ISDIR(st.st_mode))
        return NO;
    return !private || (st.st_uid == geteuid() && !(st.st_mode & 0077));
}
static BOOL makeFolder(NSString *path, BOOL private) {
    if (present(path))
        return folder(path, private);
    return [fs createDirectoryAtPath:path
               withIntermediateDirectories:NO
                                attributes:@{
                                    NSFilePosixPermissions : private ? @0700 : @0755
                                }
                                     error:nil] &&
           folder(path, private);
}
static BOOL safePath(NSString *base, NSString *relative) {
    for (NSString *part in relative.pathComponents) {
        if ([part isEqualToString:@".."] || [part isEqualToString:@"/"])
            return NO;
        base = join(base, part);
        if (!folder(base, NO))
            return NO;
    }
    return YES;
}
static BOOL verify(NSString *path, NSUInteger i) {
    if (!folder(path, NO) || !safePath(path, @"Contents/MacOS"))
        return NO;
    NSString *plist = join(path, @"Contents/Info.plist");
    NSDictionary *info = [NSDictionary dictionaryWithContentsOfFile:plist];
    if (![info[@"CFBundleIdentifier"] isEqualToString:identifiers[i]])
        return NO;
    NSString *spec = [NSString stringWithFormat:@"identifier \"%@\"", identifiers[i]];
#ifdef MM_TEAM
    spec = [spec stringByAppendingString:@" and anchor apple generic and "
                                          "certificate leaf[subject.OU] = \"" MM_TEAM "\""];
#endif
    SecStaticCodeRef code = NULL;
    SecRequirementRef requirement = NULL;
    BOOL valid = SecStaticCodeCreateWithPath((__bridge CFURLRef)[NSURL fileURLWithPath:path],
                                             kSecCSDefaultFlags, &code) == errSecSuccess &&
                 SecRequirementCreateWithString((__bridge CFStringRef)spec, kSecCSDefaultFlags,
                                                &requirement) == errSecSuccess &&
                 SecStaticCodeCheckValidity(code, kSecCSStrictValidate | kSecCSCheckAllArchitectures,
                                            requirement) == errSecSuccess;
    if (requirement)
        CFRelease(requirement);
    if (code)
        CFRelease(code);
    return valid;
}
static NSString *item(NSString *base, NSUInteger i) {
    return join(base, components[i].lastPathComponent);
}
static NSString *live(NSUInteger i) { return join(root, components[i]); }
static BOOL copyChecked(NSString *src, NSString *dst, NSUInteger i) {
    return !present(dst) && [fs copyItemAtPath:src toPath:dst error:nil] && verify(dst, i);
}
static BOOL moveChecked(NSString *src, NSString *dst) {
    // renamex_np is atomic and refuses to replace a concurrent installation.
    return renamex_np(src.fileSystemRepresentation, dst.fileSystemRepresentation, RENAME_EXCL) == 0;
}
static int perform(NSString *command, NSString *name) {
    BOOL restore = [command isEqualToString:@"restore"];
    BOOL snapshot = [command isEqualToString:@"snapshot"];
    if (!restore && !snapshot && ![command isEqualToString:@"uninstall"])
        return 2;
    if (restore != (name != nil))
        return 2;
    if (!safePath(root, @"Library/Application Support"))
        return 1;
    for (NSUInteger i = 0; i < components.count; i++) {
        if (!safePath(root, components[i].stringByDeletingLastPathComponent))
            return 1;
        if (present(live(i))) {
            if (!verify(live(i), i))
                return 1;
        } else if (snapshot)
            return 1;
    }
    vault = join(root, @"Library/Application Support/MicMesh-Recovery");
    if (!makeFolder(vault, YES))
        return 1;
    NSString *source = nil;
    if (restore) {
        NSUUID *id = [[NSUUID alloc] initWithUUIDString:name];
        if (!id)
            return 2;
        source = join(vault, id.UUIDString);
        if (!folder(source, YES))
            return 1;
        for (NSUInteger i = 0; i < components.count; i++) {
            if (!verify(item(source, i), i))
                return 1;
        }
    }
    NSString *record = join(vault, NSUUID.UUID.UUIDString);
    if (!makeFolder(record, YES))
        return 1;
    NSString *pending = join(record, @"incoming");
    if (restore && !makeFolder(pending, YES))
        return 1;
    for (NSUInteger i = 0; i < components.count; i++) {
        if (snapshot && !copyChecked(live(i), item(record, i), i))
            return 1;
        if (restore && !copyChecked(item(source, i), item(pending, i), i))
            return 1;
    }
    if (!snapshot) {
        BOOL moved[2] = {NO, NO}, placed[2] = {NO, NO}, ok = YES;
        for (NSUInteger i = 0; i < components.count; i++) {
            if (present(live(i))) {
                if (!verify(live(i), i) || !moveChecked(live(i), item(record, i))) {
                    ok = NO;
                    break;
                }
                moved[i] = YES;
            }
#ifdef MM_RECOVERY_TEST
            if (i == 1 && getenv("MM_TEST_INTERRUPTION")) {
                ok = NO;
                break;
            }
#endif
            if (restore) {
                if (!moveChecked(item(pending, i), live(i))) {
                    ok = NO;
                    break;
                }
                placed[i] = YES;
                if (!verify(live(i), i)) {
                    ok = NO;
                    break;
                }
            }
        }
        if (!ok) {
            for (NSInteger i = 1; i >= 0; i--) {
                if (placed[i] && !moveChecked(live(i), item(pending, i)))
                    fprintf(stderr, "Could not set aside replacement %ld\n", (long)i);
                if (moved[i] && !moveChecked(item(record, i), live(i)))
                    fprintf(stderr, "Retained the previous component in %s\n",
                            record.fileSystemRepresentation);
            }
            return 1;
        }
    }
    puts(record.lastPathComponent.UTF8String);
    return 0;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        fs = NSFileManager.defaultManager;
        components = @[ @"Applications/MicMesh.app", @"Library/Audio/Plug-Ins/HAL/MicMesh.driver" ];
        identifiers = @[ @"org.micmesh.desktop", @"org.micmesh.audio.driver" ];
#ifdef MM_RECOVERY_TEST
        if (argc < 3 || geteuid() == 0)
            return 2;
        root = @(argv[1]);
        if (!folder(root, YES) || ![root.lastPathComponent hasPrefix:@"fake."] ||
            ![root.stringByDeletingLastPathComponent
                isEqualToString:join(fs.currentDirectoryPath, @"target/macos")])
            return 2;
        argv++;
        argc--;
#elif defined(MM_TEAM)
        if (geteuid() != 0) {
            fputs("Administrator access required.\n", stderr);
            return 2;
        }
        root = @"/";
#else
        fputs("This development tool cannot modify the system.\n", stderr);
        return 2;
#endif
        if (argc < 2 || argc > 3) {
            fputs("Usage: micmesh-recover snapshot | uninstall | restore SNAPSHOT_UUID\n", stderr);
            return 2;
        }
        int result = perform(@(argv[1]), argc == 3 ? @(argv[2]) : nil);
        if (result)
            fputs("Recovery stopped. Check the paths, signatures and snapshot ID.\n", stderr);
        return result;
    }
}
