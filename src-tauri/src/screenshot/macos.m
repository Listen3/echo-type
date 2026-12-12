#import <AppKit/AppKit.h>
#include <stdbool.h>

void echo_screenshot_disable_animation(void *window) {
    NSWindow *overlay = (__bridge NSWindow *)window;
    overlay.animationBehavior = NSWindowAnimationBehaviorNone;
    overlay.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces
        | NSWindowCollectionBehaviorFullScreenAuxiliary;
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
