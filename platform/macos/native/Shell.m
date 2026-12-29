// SPDX-License-Identifier: AGPL-3.0-only
#import <AVFoundation/AVFoundation.h>
#import <AppKit/AppKit.h>
#import <CoreAudio/CoreAudio.h>
#import <CoreGraphics/CGSession.h>
#import <Security/Security.h>
#import <ServiceManagement/ServiceManagement.h>
#import <stdatomic.h>
#import <unistd.h>

extern void mm_emergency(bool);

static _Atomic bool inactive, asleep, screenLocked, displaysAsleep;
static _Atomic uint64_t lifecycle;
static NSMutableArray<NSNumber *> *actions;

@interface MicMeshMenu : NSObject <NSMenuDelegate>
@property(strong) NSStatusItem *item;
@property(strong) NSMenu *entries;
@property(strong) NSMenuItem *summary, *detail, *mute, *enable, *warm, *login;
@end

@implementation MicMeshMenu
- (void)menuNeedsUpdate:(NSMenu *)sender {
    if (!self.login)
        return;
    SMAppServiceStatus status = SMAppService.mainAppService.status;
    self.login.state =
        status == SMAppServiceStatusEnabled ? NSControlStateValueOn : NSControlStateValueOff;
    self.login.title = status == SMAppServiceStatusRequiresApproval ? @"批准登录启动…" : @"登录时启动";
}
- (void)clicked:(NSMenuItem *)sender {
    if (sender == self.login) {
        SMAppService *app = SMAppService.mainAppService;
        if (app.status == SMAppServiceStatusRequiresApproval) {
            [SMAppService openSystemSettingsLoginItems];
        } else {
            BOOL changed = app.status == SMAppServiceStatusEnabled ? [app unregisterAndReturnError:nil]
                                                                   : [app registerAndReturnError:nil];
            if (!changed)
                self.detail.title = @"请在“登录项”中检查启动设置";
        }
        return;
    }
    [actions addObject:@(sender.tag)];
}
- (NSMenuItem *)add:(NSString *)label tag:(NSInteger)tag {
    NSMenuItem *entry = [[NSMenuItem alloc] initWithTitle:label
                                                   action:tag ? @selector(clicked:) : NULL
                                            keyEquivalent:@""];
    entry.target = self;
    entry.enabled = tag != 0;
    entry.tag = tag;
    [self.entries addItem:entry];
    return entry;
}
- (void)session:(NSNotification *)event {
    NSString *n = event.name;
    if ([n isEqual:NSWorkspaceScreensDidSleepNotification] ||
        [n isEqual:NSWorkspaceScreensDidWakeNotification]) {
        atomic_store(&displaysAsleep, [n isEqual:NSWorkspaceScreensDidSleepNotification]);
        return;
    }
    if ([n isEqual:@"com.apple.screenIsLocked"] || [n isEqual:@"com.apple.screenIsUnlocked"]) {
        atomic_store(&screenLocked, [n isEqual:@"com.apple.screenIsLocked"]);
        return;
    }
    if ([n isEqual:NSWorkspaceSessionDidResignActiveNotification] ||
        [n isEqual:NSWorkspaceWillSleepNotification])
        mm_emergency(true);
    if ([n isEqual:NSWorkspaceSessionDidResignActiveNotification])
        atomic_store(&inactive, true);
    if ([n isEqual:NSWorkspaceSessionDidBecomeActiveNotification])
        atomic_store(&inactive, false);
    if ([n isEqual:NSWorkspaceWillSleepNotification])
        atomic_store(&asleep, true);
    if ([n isEqual:NSWorkspaceDidWakeNotification])
        atomic_store(&asleep, false);
    atomic_fetch_add(&lifecycle, 1);
}
- (void)setup:(BOOL)visible controls:(BOOL)controls {
    actions = [NSMutableArray array];
    [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
    self.entries = [[NSMenu alloc] initWithTitle:@"MicMesh"];
    self.entries.autoenablesItems = NO;
    if (visible) {
        self.item = [[NSStatusBar systemStatusBar] statusItemWithLength:NSVariableStatusItemLength];
        self.item.button.image = [NSImage imageWithSystemSymbolName:@"waveform"
                                           accessibilityDescription:@"MicMesh"];
        self.item.button.toolTip = @"MicMesh";
        self.item.menu = self.entries;
    }
    self.summary = [self add:@"MicMesh" tag:0];
    self.detail = [self add:@"正在检查设备…" tag:0];
    [self.entries addItem:NSMenuItem.separatorItem];
    self.enable = [self add:@"启用麦克风…" tag:1];
    self.enable.hidden = !controls;
    self.mute = [self add:@"全局静音" tag:2];
    self.warm = [self add:@"关闭持续预热" tag:3];
    self.warm.hidden = YES;
    [self add:@"打开专业控制台…" tag:4];
    [self.entries addItem:NSMenuItem.separatorItem];
    if (controls && visible && [NSBundle.mainBundle.bundleIdentifier isEqual:@"org.micmesh.desktop"]) {
        self.login = [self add:@"登录时启动" tag:6];
        self.entries.delegate = self;
    }
    [self add:@"退出 MicMesh" tag:5];
    if (!visible)
        return;
    // Screen lock notifications are advisory. Revalidate the console user
    // independently before capture and suspend on a login session change.
    for (NSString *n in @[ @"com.apple.screenIsLocked", @"com.apple.screenIsUnlocked" ])
        [NSDistributedNotificationCenter.defaultCenter addObserver:self
                                                          selector:@selector(session:)
                                                              name:n
                                                            object:nil];
    for (NSString *n in @[
             NSWorkspaceScreensDidSleepNotification, NSWorkspaceScreensDidWakeNotification,
             NSWorkspaceSessionDidResignActiveNotification,
             NSWorkspaceSessionDidBecomeActiveNotification, NSWorkspaceWillSleepNotification,
             NSWorkspaceDidWakeNotification
         ])
        [NSWorkspace.sharedWorkspace.notificationCenter addObserver:self
                                                           selector:@selector(session:)
                                                               name:n
                                                             object:nil];
}
@end

static MicMeshMenu *menu;
static OSStatus resetAudio(AudioObjectID id, UInt32 n, const AudioObjectPropertyAddress *a, void *ctx) {
    atomic_fetch_add(&lifecycle, 1);
    return noErr;
}
void mm_menu_create(bool visible, bool controls) {
    menu = [MicMeshMenu new];
    [menu setup:visible controls:controls];
    if (!visible)
        return;
    AudioObjectPropertyAddress a = {kAudioHardwarePropertyServiceRestarted,
                                    kAudioObjectPropertyScopeGlobal, 0};
    AudioObjectAddPropertyListener(kAudioObjectSystemObject, &a, resetAudio, NULL);
}
#ifdef MM_VISUAL_TEST
bool mm_menu_test_action(int tag) {
    if (menu.item || !menu.entries)
        return false;
    NSMenuItem *entry = [menu.entries itemWithTag:tag];
    if (!entry || entry.hidden || !entry.enabled)
        return false;
    [menu.entries performActionForItemAtIndex:[menu.entries indexOfItem:entry]];
    return true;
}
#endif
int mm_menu_next(void) {
    if (!actions.count)
        return 0;
    int v = actions.firstObject.intValue;
    [actions removeObjectAtIndex:0];
    return v;
}
void mm_menu_update(const char *status, const char *detail, bool muted, bool warm, bool enabled,
                    bool live) {
    @autoreleasepool {
        NSString *name = muted ? @"mic.slash.fill" : live ? @"waveform.circle.fill" : @"waveform";
        menu.item.button.image = [NSImage imageWithSystemSymbolName:name
                                           accessibilityDescription:@"MicMesh"];
        menu.summary.title = [@"MicMesh   " stringByAppendingString:@(status)];
        menu.detail.title = @(detail);
        menu.item.button.toolTip = menu.summary.title;
        menu.mute.title = muted ? @"解除全局静音" : @"全局静音";
        menu.warm.hidden = !warm;
        menu.warm.enabled = warm;
        menu.enable.title = enabled ? @"停用麦克风" : @"启用麦克风…";
    }
}

int mm_access(void) {
    @autoreleasepool {
        switch ([AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio]) {
        case AVAuthorizationStatusAuthorized:
            return 1;
        case AVAuthorizationStatusDenied:
            return -1;
        case AVAuthorizationStatusRestricted:
            return -2;
        default:
            return 0;
        }
    }
}
void mm_request(void) {
    if (mm_access() == 0)
        [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio
                                 completionHandler:^(BOOL granted){
                                 }];
    else if (mm_access() == -1)
        [NSWorkspace.sharedWorkspace
            openURL:[NSURL URLWithString:@"x-apple.systempreferences:com.apple.preference.security?"
                                         @"Privacy_Microphone"]];
}
int mm_console_state(void) {
    CFDictionaryRef current = CGSessionCopyCurrentDictionary();
    if (!current)
        return 2;
    CFNumberRef user = CFDictionaryGetValue(current, kCGSessionUserIDKey);
    int uid = -1;
    bool allowed = user && CFGetTypeID(user) == CFNumberGetTypeID() &&
                   CFNumberGetValue(user, kCFNumberIntType, &uid) && (uid_t)uid == geteuid() &&
                   CFDictionaryGetValue(current, kCGSessionOnConsoleKey) == kCFBooleanTrue;
    bool locked = atomic_load(&screenLocked) || atomic_load(&displaysAsleep) ||
                  CFDictionaryGetValue(current, CFSTR("CGSSessionScreenIsLocked")) == kCFBooleanTrue;
    CFRelease(current);
    return !allowed ? 2 : locked ? 1 : 0;
}
bool mm_suspended(void) { return atomic_load(&asleep) || atomic_load(&inactive); }
uint64_t mm_lifecycle(void) { return atomic_load(&lifecycle); }

// The voice template is deliberately separate from ordinary preferences.
// No microphone sample data is stored in the login keychain.
static NSDictionary *key(void) {
    return @{
        (__bridge id)kSecClass : (__bridge id)kSecClassGenericPassword,
        (__bridge id)kSecAttrService : @"org.micmesh.desktop.voice",
        (__bridge id)kSecAttrAccount : @"speaker-template-v1",
        (__bridge id)kSecAttrSynchronizable : @NO
    };
}
int mm_secret_read(unsigned char *dst, int capacity) {
    @autoreleasepool {
        NSMutableDictionary *query = [key() mutableCopy];
        query[(__bridge id)kSecReturnData] = @YES;
        CFTypeRef raw = NULL;
        OSStatus s = SecItemCopyMatching((__bridge CFDictionaryRef)query, &raw);
        if (s == errSecItemNotFound)
            return 0;
        if (s != errSecSuccess)
            return -1;
        NSData *data = CFBridgingRelease(raw);
        if (data.length > (NSUInteger)capacity)
            return -1;
        memcpy(dst, data.bytes, data.length);
        return (int)data.length;
    }
}
bool mm_secret_write(const unsigned char *src, int length) {
    @autoreleasepool {
        if (!length) {
            OSStatus status = SecItemDelete((__bridge CFDictionaryRef)key());
            return status == errSecSuccess || status == errSecItemNotFound;
        }
        NSData *data = [NSData dataWithBytes:src length:length];
        NSDictionary *v = @{(__bridge id)kSecValueData : data};
        OSStatus s = SecItemUpdate((__bridge CFDictionaryRef)key(), (__bridge CFDictionaryRef)v);
        if (s == errSecItemNotFound) {
            NSMutableDictionary *q = [key() mutableCopy];
            [q addEntriesFromDictionary:v];
            q[(__bridge id)kSecAttrAccessible] =
                (__bridge id)kSecAttrAccessibleWhenUnlockedThisDeviceOnly;
            s = SecItemAdd((__bridge CFDictionaryRef)q, NULL);
        }
        return s == errSecSuccess;
    }
}

bool mm_simulation_only(void) {
    @autoreleasepool {
        return [[NSBundle.mainBundle objectForInfoDictionaryKey:@"MicMeshSimulationOnly"] boolValue];
    }
}
