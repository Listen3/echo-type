#import <AppKit/AppKit.h>
#include "macos_native.h"

typedef struct {
    uint32_t background, border, text, muted, button, label, accent;
    CGFloat radius;
} Palette;

static const Palette palettes[] = {
    {0xffffffff, 0xe4e4e7ff, 0x27272aff, 0x9ca3afff, 0xf4f4f5ff, 0x52525bff, 0x71717aff, 8},
    {0xfaf8f4ff, 0xe5e0d5ff, 0x292524ff, 0xa8a29eff, 0xefece4ff, 0x57534eff, 0x78716cff, 7},
    {0xfaf4edff, 0xe2d6cfff, 0x575279ff, 0x9893a5ff, 0xf2e9e1ff, 0xb4637aff, 0xb4637aff, 8},
    {0xf3f8f4ff, 0xcde0d3ff, 0x1e352bff, 0x6d8a7bff, 0xe2efe6ff, 0x2d6a4fff, 0x2d6a4fff, 8},
    {0x242632ff, 0x3b3f54ff, 0xf8f8f2ff, 0x929bc2ff, 0x343746ff, 0xbd93f9ff, 0xbd93f9ff, 8},
    {0x1a1a1ddb, 0xffffff24, 0xf4f4f5f0, 0xa1a1aac7, 0xffffff1f, 0xd4d4d8e6, 0xe4e4e7d9, 6},
    {0x1b1f26ff, 0x2b323dff, 0xd8dee9ff, 0x6d788aff, 0x272d37ff, 0x9aa5b5ff, 0x94a3b8ff, 8},
    {0x282828ff, 0x504945ff, 0xebdbb2ff, 0xa89984ff, 0x3c3836ff, 0xfabd2fff, 0xfabd2fff, 8},
};

enum { Loading, Ready, Error };
enum { Accept, Dismiss, CycleLanguage, Pin };

static EchoActionCallback action_callback;

static NSColor *color(uint32_t rgba, CGFloat alpha) {
    return [NSColor colorWithSRGBRed:(rgba >> 24) / 255.0 green:((rgba >> 16) & 255) / 255.0
        blue:((rgba >> 8) & 255) / 255.0 alpha:(rgba & 255) / 255.0 * alpha];
}

static CGFloat clamp(CGFloat value, CGFloat lower, CGFloat upper) {
    return fmax(lower, fmin(value, upper));
}

static CGFloat desktop_top(void) {
    return NSMaxY(NSScreen.screens.firstObject.frame);
}

static NSScreen *screen_near(NSPoint point) {
    NSScreen *best = NSScreen.screens.firstObject;
    CGFloat distance = INFINITY;
    for (NSScreen *screen in NSScreen.screens) {
        NSRect frame = screen.frame;
        CGFloat dx = point.x - clamp(point.x, NSMinX(frame), NSMaxX(frame));
        CGFloat dy = point.y - clamp(point.y, NSMinY(frame), NSMaxY(frame));
        if (dx * dx + dy * dy < distance) {
            distance = dx * dx + dy * dy;
            best = screen;
        }
    }
    return best;
}

static NSRect clamped_frame(NSRect frame, NSRect screen) {
    frame.origin.x = clamp(frame.origin.x, NSMinX(screen), NSMaxX(screen) - frame.size.width);
    frame.origin.y = clamp(frame.origin.y, NSMinY(screen), NSMaxY(screen) - frame.size.height);
    return frame;
}

@interface EchoPanel : NSPanel
@end
@implementation EchoPanel
- (BOOL)canBecomeKeyWindow { return NO; }
- (BOOL)canBecomeMainWindow { return NO; }
@end

@interface EchoOverlayView : NSView
@property(nonatomic) EchoOverlay style;
@property(nonatomic, copy) NSString *language;
@property(nonatomic, strong) NSAttributedString *text;
@property(nonatomic, strong) NSTrackingArea *tracker;
@property(nonatomic) NSRect languageRect, textRect, useRect, closeRect;
@property(nonatomic) NSSize textSize;
@property(nonatomic) CGFloat opacity;
@property(nonatomic) bool hover, dragging;
@property(nonatomic) NSPoint mouseStart, windowStart;
@property(nonatomic, strong) NSTimer *timer;
- (void)apply:(EchoOverlay)style language:(NSString *)language text:(NSString *)text font:(NSString *)font;
@end

@implementation EchoOverlayView

- (BOOL)isFlipped { return YES; }
- (BOOL)acceptsFirstMouse:(NSEvent *)event { (void)event; return YES; }

- (void)updateTrackingAreas {
    [super updateTrackingAreas];
    if (_tracker) [self removeTrackingArea:_tracker];
    _tracker = [[NSTrackingArea alloc] initWithRect:NSZeroRect
        options:NSTrackingMouseEnteredAndExited | NSTrackingActiveAlways | NSTrackingInVisibleRect
        owner:self userInfo:nil];
    [self addTrackingArea:_tracker];
}

- (void)mouseEntered:(NSEvent *)event {
    (void)event;
    _hover = true;
    self.window.alphaValue = 1;
    self.needsDisplay = YES;
}

- (void)mouseExited:(NSEvent *)event {
    (void)event;
    _hover = false;
    self.window.alphaValue = _opacity;
    self.needsDisplay = YES;
}

- (void)mouseDown:(NSEvent *)event {
    (void)event;
    _mouseStart = NSEvent.mouseLocation;
    _windowStart = self.window.frame.origin;
    _dragging = false;
}

- (void)mouseDragged:(NSEvent *)event {
    (void)event;
    NSPoint point = NSEvent.mouseLocation;
    CGFloat dx = point.x - _mouseStart.x;
    CGFloat dy = point.y - _mouseStart.y;
    if (!_dragging && hypot(dx, dy) < 4) return;
    _dragging = true;
    NSRect frame = self.window.frame;
    frame.origin = NSMakePoint(_windowStart.x + dx, _windowStart.y + dy);
    [self.window setFrameOrigin:clamped_frame(frame, screen_near(point).visibleFrame).origin];
}

- (void)mouseUp:(NSEvent *)event {
    if (_dragging) {
        _dragging = false;
        NSRect frame = self.window.frame;
        action_callback(Pin, lround(NSMinX(frame)), lround(desktop_top() - NSMaxY(frame)));
        return;
    }
    NSPoint point = [self convertPoint:event.locationInWindow fromView:nil];
    if (NSPointInRect(point, _closeRect)) action_callback(Dismiss, 0, 0);
    else if (NSPointInRect(point, _languageRect)) action_callback(CycleLanguage, 0, 0);
    else if (_style.status == Ready && (NSPointInRect(point, _useRect) || NSPointInRect(point, _textRect))) {
        action_callback(Accept, 0, 0);
    }
}

static void draw_label(NSString *string, NSRect rect, NSFont *font, NSColor *foreground) {
    NSDictionary *attrs = @{ NSFontAttributeName:font, NSForegroundColorAttributeName:foreground };
    NSSize size = [string sizeWithAttributes:attrs];
    [string drawAtPoint:NSMakePoint(NSMidX(rect) - size.width / 2, NSMidY(rect) - size.height / 2)
        withAttributes:attrs];
}

- (void)drawRect:(NSRect)dirty {
    (void)dirty;
    Palette p = palettes[_style.theme];
    NSBezierPath *card = [NSBezierPath bezierPathWithRoundedRect:NSInsetRect(self.bounds, 0.5, 0.5)
        xRadius:p.radius yRadius:p.radius];
    [color(p.background, _hover ? 255.0 / (p.background & 255) : 1) setFill];
    [card fill];
    [color(p.border, 1) setStroke];
    [card stroke];
    [color(p.muted, _hover ? 0.65 : 0.30) setFill];
    for (int row = 0; row < 3; ++row) {
        for (int col = 0; col < 2; ++col) {
            [[NSBezierPath bezierPathWithOvalInRect:NSMakeRect(7 + col * 3, _languageRect.origin.y + 5 + row * 3.5, 2, 2)] fill];
        }
    }
    draw_label(_language, _languageRect, [NSFont systemFontOfSize:10 weight:NSFontWeightMedium],
        color(p.muted, _hover ? 0.95 : 0.78));
    if (_style.status == Loading) {
        CGFloat alpha = 0.625 + 0.375 * sin(NSProcessInfo.processInfo.systemUptime * 4.5);
        [color(p.accent, alpha) setFill];
        [[NSBezierPath bezierPathWithOvalInRect:NSMakeRect(NSMaxX(_languageRect), NSMinY(_languageRect) + 1, 5, 5)] fill];
    }
    if (_style.status == Ready) {
        [color(p.button, 1) setFill];
        [[NSBezierPath bezierPathWithRoundedRect:_useRect xRadius:4 yRadius:4] fill];
        draw_label(@"使用", _useRect, [NSFont systemFontOfSize:10 weight:NSFontWeightMedium], color(p.label, 1));
    }
    draw_label(@"×", _closeRect, [NSFont systemFontOfSize:15], color(p.muted, 1));

    [NSGraphicsContext saveGraphicsState];
    NSRectClip(_textRect);
    if (_style.lines > 1) {
        [_text drawWithRect:NSMakeRect(NSMinX(_textRect), NSMinY(_textRect) + (NSHeight(_textRect) - _textSize.height) *
            (_textSize.height <= NSHeight(_textRect) ? 0.5 : 1),
            NSWidth(_textRect), _textSize.height + 1)
            options:NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading];
    } else {
        [_text drawAtPoint:NSMakePoint(NSMinX(_textRect) - fmax(0, _textSize.width - NSWidth(_textRect)),
            NSMidY(_textRect) - _textSize.height / 2)];
    }
    [NSGraphicsContext restoreGraphicsState];
}

- (void)apply:(EchoOverlay)style language:(NSString *)language text:(NSString *)text font:(NSString *)fontName {
    _style = style;
    _style.lines = style.status == Error ? 1 : clamp(style.lines, 1, 5);
    _language = language;
    CGFloat size = clamp(style.size, 11, 20);
    NSFont *font = nil;
    if ([fontName isEqualToString:@"mono"]) font = [NSFont monospacedSystemFontOfSize:size weight:NSFontWeightRegular];
    else if ([fontName isEqualToString:@"serif"]) font = [NSFont fontWithName:@"Kaiti SC" size:size] ?: [NSFont fontWithName:@"Georgia" size:size];
    else if ([fontName isEqualToString:@"pingfang"] || [fontName isEqualToString:@"yahei"]) font = [NSFont fontWithName:@"PingFang SC" size:size];
    font = font ?: [NSFont systemFontOfSize:size];
    uint32_t ink = style.status == Error ? 0xf87171ff : palettes[style.theme].text;
    CGFloat lineHeight = fmax(19, ceil(size * 1.45));
    NSMutableParagraphStyle *paragraph = [NSMutableParagraphStyle new];
    paragraph.minimumLineHeight = lineHeight;
    paragraph.maximumLineHeight = lineHeight;
    NSDictionary *attributes = @{ NSFontAttributeName:font, NSParagraphStyleAttributeName:paragraph,
        NSForegroundColorAttributeName:color(ink, style.status == Loading ? 0.72 : 1) };
    if (_style.lines == 1) text = [[text componentsSeparatedByCharactersInSet:NSCharacterSet.newlineCharacterSet] componentsJoinedByString:@" "];
    _text = [[NSAttributedString alloc] initWithString:text attributes:attributes];

    EchoRect a = style.anchor;
    CGFloat top = desktop_top();
    NSPoint point = style.pinned ? NSMakePoint(a.x, top - a.y)
        : a.width > 0 ? NSMakePoint(a.x + a.width / 2.0, top - a.y - a.height / 2.0)
        : NSEvent.mouseLocation;
    NSRect screen = screen_near(point).visibleFrame;
    CGFloat label = fmax(14, ceil([language sizeWithAttributes:@{
        NSFontAttributeName:[NSFont systemFontOfSize:10 weight:NSFontWeightMedium]
    }].width));
    bool ready = style.status == Ready;
    CGFloat chrome = 7 + 6 + 6 + label + 6 + 6 + (ready ? 37 : 0) + 16 + 7;
    CGFloat naturalWidth = _text.size.width;
    CGFloat width = style.sync_width && !style.pinned && a.width > 0 ? fmax(180, a.width)
        : clamp(ceil(naturalWidth) + chrome + 6, 260, 680);
    width = fmin(width, screen.size.width);
    CGFloat textWidth = fmax(1, width - chrome);
    CGFloat padding = _style.lines == 1 ? 4 : 6;
    CGFloat viewport;
    if (_style.lines > 1) {
        _textSize = [_text boundingRectWithSize:NSMakeSize(textWidth, CGFLOAT_MAX)
            options:NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading].size;
        viewport = clamp(ceil(_textSize.height), lineHeight, lineHeight * _style.lines);
        _textSize.height = ceil(_textSize.height);
    } else {
        _textSize = _text.size;
        viewport = lineHeight;
    }
    CGFloat height = fmax(32, viewport + padding * 2);
    bool multi = _style.lines > 1 && _textSize.height > lineHeight;
    CGFloat row = multi ? padding : (height - 19) / 2;
    _languageRect = NSMakeRect(19, row, label, 19);
    _closeRect = NSMakeRect(width - 23, row, 16, 19);
    _useRect = ready ? NSMakeRect(NSMinX(_closeRect) - 37, row + 1, 34, 17) : NSZeroRect;
    _textRect = NSMakeRect(NSMaxX(_languageRect) + 6, multi ? padding : (height - viewport) / 2,
        textWidth, viewport);

    CGFloat x = a.width > 0 || style.pinned ? a.x : point.x - width / 2;
    CGFloat y = (a.width > 0 || style.pinned ? top - a.y : point.y) - height;
    if (!style.pinned) {
        y += height + 8;
        if (y + height > NSMaxY(screen)) y = y - height - a.height - 16;
    }
    NSRect frame = clamped_frame(NSMakeRect(x, y, width, height), screen);
    if (_dragging) frame.origin = self.window.frame.origin;
    [self.window setFrame:frame display:NO];
    _hover = NSPointInRect(NSEvent.mouseLocation, frame);
    _opacity = clamp(style.opacity / 100.0, 0.25, 1);
    self.window.alphaValue = _hover ? 1 : _opacity;
    self.needsDisplay = YES;
    [self.window orderFrontRegardless];

    if (style.status == Loading && !_timer) {
        __weak EchoOverlayView *view = self;
        _timer = [NSTimer timerWithTimeInterval:1.0 / 20 repeats:YES block:^(__unused NSTimer *timer) {
            view.needsDisplay = YES;
        }];
        [NSRunLoop.mainRunLoop addTimer:_timer forMode:NSRunLoopCommonModes];
    } else if (style.status != Loading) {
        [_timer invalidate];
        _timer = nil;
    }
}
@end

static EchoPanel *panel;
static EchoOverlayView *content;
static NSUInteger visibility_generation;

void echo_overlay_start(EchoActionCallback callback) {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (panel) return;
        action_callback = callback;
        panel = [[EchoPanel alloc] initWithContentRect:NSMakeRect(0, 0, 260, 32)
            styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
            backing:NSBackingStoreBuffered defer:YES];
        panel.level = NSFloatingWindowLevel;
        panel.floatingPanel = YES;
        panel.hidesOnDeactivate = NO;
        panel.becomesKeyOnlyIfNeeded = YES;
        panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces
            | NSWindowCollectionBehaviorFullScreenAuxiliary | NSWindowCollectionBehaviorIgnoresCycle;
        panel.opaque = NO;
        panel.backgroundColor = NSColor.clearColor;
        panel.hasShadow = YES;
        panel.releasedWhenClosed = NO;
        content = [[EchoOverlayView alloc] initWithFrame:NSMakeRect(0, 0, 260, 32)];
        panel.contentView = content;
    });
}

void echo_overlay_render(const EchoOverlay *overlay) {
    @autoreleasepool {
        NSString *text = [NSString stringWithUTF8String:overlay->text];
        NSString *language = [NSString stringWithUTF8String:overlay->language];
        NSString *font = [NSString stringWithUTF8String:overlay->font];
        EchoOverlay style = *overlay;
        style.text = style.language = style.font = NULL;
        dispatch_async(dispatch_get_main_queue(), ^{
            ++visibility_generation;
            [content apply:style language:language text:text font:font];
        });
    }
}

void echo_overlay_hide(bool fade) {
    dispatch_async(dispatch_get_main_queue(), ^{
        NSUInteger generation = ++visibility_generation;
        [content.timer invalidate];
        content.timer = nil;
        if (!fade || !panel.visible) {
            [panel orderOut:nil];
            content.dragging = false;
            return;
        }
        CGFloat alpha = panel.alphaValue;
        NSTimeInterval start = NSProcessInfo.processInfo.systemUptime;
        NSTimer *timer = [NSTimer timerWithTimeInterval:1.0 / 60 repeats:YES block:^(NSTimer *tick) {
            if (generation != visibility_generation) {
                [tick invalidate];
                return;
            }
            CGFloat remaining = fmax(0, 1 - (NSProcessInfo.processInfo.systemUptime - start) / 0.15);
            panel.alphaValue = alpha * remaining;
            if (remaining == 0) {
                [tick invalidate];
                [panel orderOut:nil];
                content.dragging = false;
            }
        }];
        [NSRunLoop.mainRunLoop addTimer:timer forMode:NSRunLoopCommonModes];
    });
}
