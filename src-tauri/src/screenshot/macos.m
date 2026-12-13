#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <Vision/Vision.h>
#import <objc/runtime.h>
#include <stdbool.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>

bool echo_screenshot_access(bool request) {
    if (CGPreflightScreenCaptureAccess()) return true;
    if (!request) return false;
    if (CGRequestScreenCaptureAccess()) return true;

    // After a denial macOS may not show the permission prompt again.
    NSString *pane;
    if (@available(macOS 13.0, *)) {
        pane = @"x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_ScreenCapture";
    } else {
        pane = @"x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";
    }
    [NSWorkspace.sharedWorkspace openURL:[NSURL URLWithString:pane]];
    return false;
}

void echo_screenshot_explain_permission(void) {
    // Coalesce repeated shortcuts before queuing work on AppKit's main thread.
    static atomic_bool pending = false;
    if (atomic_exchange(&pending, true)) return;
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!CGPreflightScreenCaptureAccess()) {
            NSAlert *alert = [NSAlert new];
            alert.alertStyle = NSAlertStyleInformational;
            alert.messageText = @"截图翻译需要屏幕录制权限";
            alert.informativeText = @"EchoType 需要读取你框选的区域，才能识别并翻译其中的文字。";
            [alert addButtonWithTitle:@"前往授权"];
            [alert addButtonWithTitle:@"取消"].keyEquivalent = @"\e";

            NSRunningApplication *previous = NSWorkspace.sharedWorkspace.frontmostApplication;
            if (@available(macOS 14.0, *)) {
                [NSApp activate];
            } else {
                [NSApp activateIgnoringOtherApps:YES];
            }
            if ([alert runModal] == NSAlertFirstButtonReturn) {
                echo_screenshot_access(true);
            } else if (NSApp.isActive && previous && !previous.isActive) {
                [previous activateWithOptions:0];
            }
        }
        atomic_store(&pending, false);
    });
}

// A regular key window activates EchoType. Ordering it out for the capture
// then promotes Settings, which can even end up in the captured pixels.
@interface EchoScreenshotPanel : NSPanel
@property(nonatomic, weak) NSView *originalParent;
@end

@implementation EchoScreenshotPanel
- (BOOL)canBecomeKeyWindow { return YES; } // Escape belongs to the selection.
- (BOOL)canBecomeMainWindow { return NO; }
@end

static char screenshotPanelKey;

bool echo_screenshot_set_visible(void *webview, bool visible) {
    NSView *view = (__bridge NSView *)webview;
    NSWindow *host = view.window;
    if (!host) return false;
    if ([host isKindOfClass:EchoScreenshotPanel.class]) {
        if (visible) return true;
        EchoScreenshotPanel *panel = (EchoScreenshotPanel *)host;
        [panel orderOut:nil];
        NSView *parent = panel.originalParent;
        if (!parent) return false;
        [parent addSubview:view];
        view.frame = parent.bounds;
        return true;
    }
    if (!visible) return true;

    // Keep Tauri's window hidden. Borrow just its WebView while the panel is
    // on screen and return it before Tauri can reclaim the idle window.
    EchoScreenshotPanel *panel = objc_getAssociatedObject(host, &screenshotPanelKey);
    if (!panel) {
        panel = [[EchoScreenshotPanel alloc] initWithContentRect:host.frame
            styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
            backing:NSBackingStoreBuffered defer:NO];
        panel.title = host.title;
        panel.animationBehavior = NSWindowAnimationBehaviorNone;
        panel.level = NSFloatingWindowLevel;
        panel.hidesOnDeactivate = NO;
        panel.becomesKeyOnlyIfNeeded = NO;
        panel.opaque = NO;
        panel.backgroundColor = NSColor.clearColor;
        panel.hasShadow = NO;
        panel.releasedWhenClosed = NO;
        panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces
            | NSWindowCollectionBehaviorFullScreenAuxiliary | NSWindowCollectionBehaviorIgnoresCycle;
        objc_setAssociatedObject(host, &screenshotPanelKey, panel, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    }
    [panel setFrame:host.frame display:NO animate:NO];
    panel.originalParent = view.superview;
    [panel.contentView addSubview:view];
    view.frame = panel.contentView.bounds;
    [panel makeFirstResponder:view];
    [panel makeKeyAndOrderFront:nil];
    return true;
}

bool echo_screenshot_position(void *window, int *x, int *y) {
    NSPoint mouse = NSEvent.mouseLocation;
    NSArray<NSScreen *> *screens = NSScreen.screens;
    for (NSScreen *screen in screens) {
        NSRect frame = screen.frame;
        if (NSMouseInRect(mouse, frame, NO)) {
            [(__bridge NSWindow *)window setFrame:frame display:NO animate:NO];
            *x = (int)NSMinX(frame);
            *y = (int)(NSMaxY(screens.firstObject.frame) - NSMaxY(frame));
            return true;
        }
    }
    return false;
}

void echo_screenshot_free_text(char *ptr) {
    free(ptr);
}

char *echo_screenshot_probe_text(const uint8_t *png, size_t len) {
    if (!png || len == 0) return NULL;
    @autoreleasepool {
        NSData *data = [NSData dataWithBytesNoCopy:(void *)png length:len freeWhenDone:NO];
        VNImageRequestHandler *handler = [[VNImageRequestHandler alloc] initWithData:data options:@{}];
        NSMutableArray<NSString *> *lines = [NSMutableArray array];
        VNRecognizeTextRequest *request = [[VNRecognizeTextRequest alloc] initWithCompletionHandler:^(VNRequest *req, NSError *err) {
            if (err) return;
            for (VNRecognizedTextObservation *obs in req.results) {
                VNRecognizedText *top = [obs topCandidates:1].firstObject;
                if (top.string.length > 0) {
                    [lines addObject:top.string];
                }
            }
        }];
        request.recognitionLevel = VNRequestTextRecognitionLevelFast;
        request.usesLanguageCorrection = NO;
        request.recognitionLanguages = @[@"zh-Hans", @"en-US", @"ja-JP", @"ko-KR"];
        NSError *error = nil;
        if (![handler performRequests:@[request] error:&error] || error || lines.count == 0) {
            return NULL;
        }
        NSString *joined = [lines componentsJoinedByString:@" "];
        return joined.UTF8String ? strdup(joined.UTF8String) : NULL;
    }
}
