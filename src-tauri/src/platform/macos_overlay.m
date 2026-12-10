#import <AppKit/AppKit.h>
#import <os/log.h>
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
enum {
    Accept = 0,
    Dismiss = 1,
    CycleLanguage = 2,
    Pin = 3,
    Copy = 4,
    Retranslate = 5,
    SetTargetLang = 6,
    ToggleEchoMode = 7,
    PauseListening = 8,
    ExcludeApp = 9,
    ResetPin = 10,
    OpenSettings = 11,
    LangTagBase = 100,
};

static EchoActionCallback action_callback;
static bool overlay_menu_open = false;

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

static NSRect selection_panel_frame(NSRect anchor, NSSize size, NSRect screen) {
    const CGFloat gap = 8;
    CGFloat left = NSMinX(anchor);
    CGFloat room_right = NSMaxX(screen) - left;
    if (room_right < fmin(340, NSWidth(screen) / 2)) {
        left = NSMaxX(anchor) - size.width;
    }
    CGFloat room_below = NSMinY(anchor) - NSMinY(screen) - gap;
    CGFloat room_above = NSMaxY(screen) - NSMaxY(anchor) - gap;
    // Pick a side from the available space so streaming or a cached reply cannot flip the panel.
    bool below = room_below >= fmin(220, NSHeight(screen) / 2) || room_below >= room_above;
    CGFloat bottom = below ? NSMinY(anchor) - gap - size.height : NSMaxY(anchor) + gap;
    return clamped_frame(NSMakeRect(left, bottom, size.width, size.height), screen);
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
@property(nonatomic, copy) NSString *targetLang;
@property(nonatomic, copy) NSString *appId;
@property(nonatomic, strong) NSAttributedString *text;
@property(nonatomic, strong) NSTrackingArea *tracker;
@property(nonatomic) NSRect languageRect, textRect, useRect, copyRect, loadingRect, closeRect;
@property(nonatomic) NSSize textSize;
@property(nonatomic) CGFloat textAlignmentOffset;
@property(nonatomic) bool wrapsText;
@property(nonatomic) CGFloat opacity, scrollOffset, maxScroll;
@property(nonatomic) bool hover, dragging, userScrolled, copiedFeedback;
@property(nonatomic) NSPoint mouseStart, windowStart;
@property(nonatomic, strong) NSTimer *timer, *copiedTimer;
- (void)apply:(EchoOverlay)style language:(NSString *)language targetLang:(NSString *)targetLang appId:(NSString *)appId text:(NSString *)text font:(NSString *)font;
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
    else if (_style.read_only && _style.status == Ready && NSPointInRect(point, _copyRect)) {
        [self triggerCopiedFeedback];
        action_callback(Copy, 0, 0);
    } else if (!_style.read_only && _style.status == Ready
        && (NSPointInRect(point, _useRect) || NSPointInRect(point, _textRect))) {
        action_callback(Accept, 0, 0);
    }
}

- (void)triggerCopiedFeedback {
    _copiedFeedback = true;
    [_copiedTimer invalidate];
    __weak EchoOverlayView *view = self;
    _copiedTimer = [NSTimer timerWithTimeInterval:1.2 repeats:NO block:^(__unused NSTimer *t) {
        view.copiedFeedback = false;
        view.needsDisplay = YES;
    }];
    [NSRunLoop.mainRunLoop addTimer:_copiedTimer forMode:NSRunLoopCommonModes];
    self.needsDisplay = YES;
}

static NSString *truncate_app_id(NSString *appId) {
    if (appId.length <= 28) return appId;
    return [[appId substringToIndex:27] stringByAppendingString:@"…"];
}

- (NSMenuItem *)makeMenuItem:(NSString *)title tag:(NSInteger)tag enabled:(BOOL)enabled {
    NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:title action:@selector(handleMenuAction:) keyEquivalent:@""];
    item.target = self;
    item.tag = tag;
    item.enabled = enabled;
    return item;
}

- (void)handleMenuAction:(NSMenuItem *)sender {
    NSInteger tag = sender.tag;
    if (tag >= LangTagBase) {
        action_callback(SetTargetLang, (int32_t)(tag - LangTagBase), 0);
        return;
    }
    if (tag == Copy && _style.read_only) {
        [self triggerCopiedFeedback];
    }
    action_callback((int32_t)tag, 0, 0);
}

- (void)rightMouseDown:(NSEvent *)event {
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@""];
    menu.autoenablesItems = NO;

    BOOL isReady = _style.status == Ready;
    BOOL isLoading = _style.status == Loading;

    [menu addItem:[self makeMenuItem:@"复制译文" tag:Copy enabled:isReady]];
    if (!_style.read_only) {
        [menu addItem:[self makeMenuItem:@"替换原文" tag:Accept enabled:isReady]];
    }
    [menu addItem:[self makeMenuItem:@"重新翻译" tag:Retranslate enabled:!isLoading]];
    [menu addItem:NSMenuItem.separatorItem];

    NSMenuItem *langParent = [[NSMenuItem alloc] initWithTitle:@"翻译为" action:nil keyEquivalent:@""];
    NSMenu *langSub = [[NSMenu alloc] initWithTitle:@"翻译为"];
    langSub.autoenablesItems = NO;
    NSArray<NSArray<NSString *> *> *langs = @[
        @[@"zh", @"中文 (ZH)"],
        @[@"en", @"English (EN)"],
        @[@"ja", @"日本語 (JA)"],
        @[@"ko", @"한국어 (KO)"],
        @[@"fr", @"Français (FR)"],
        @[@"de", @"Deutsch (DE)"],
        @[@"es", @"Español (ES)"],
    ];
    NSString *curLang = (_targetLang ?: @"").lowercaseString;
    for (NSUInteger i = 0; i < langs.count; ++i) {
        NSString *code = langs[i][0];
        NSString *label = langs[i][1];
        NSMenuItem *langItem = [self makeMenuItem:label tag:LangTagBase + (NSInteger)i enabled:YES];
        BOOL checked = [curLang isEqualToString:code]
            || ([code isEqualToString:@"zh"] && ([curLang isEqualToString:@"zh-cn"] || [curLang isEqualToString:@"zh-hans"]));
        langItem.state = checked ? NSControlStateValueOn : NSControlStateValueOff;
        [langSub addItem:langItem];
    }
    langParent.submenu = langSub;
    [menu addItem:langParent];

    NSString *echoTitle = _style.echo_mode ? @"关闭回声模式（改用快捷键）" : @"开启回声模式";
    [menu addItem:[self makeMenuItem:echoTitle tag:ToggleEchoMode enabled:YES]];
    [menu addItem:[self makeMenuItem:@"暂停实时监听" tag:PauseListening enabled:YES]];

    NSString *trimmedApp = [_appId stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
    BOOL hasApp = trimmedApp.length > 0;
    if (hasApp || _style.pinned) {
        [menu addItem:NSMenuItem.separatorItem];
        if (hasApp) {
            NSString *excludeTitle = [NSString stringWithFormat:@"不在「%@」中自动翻译", truncate_app_id(trimmedApp)];
            [menu addItem:[self makeMenuItem:excludeTitle tag:ExcludeApp enabled:YES]];
        }
        if (_style.pinned) {
            [menu addItem:[self makeMenuItem:@"取消置顶（恢复跟随）" tag:ResetPin enabled:YES]];
        }
    }

    [menu addItem:NSMenuItem.separatorItem];
    [menu addItem:[self makeMenuItem:@"打开设置…" tag:OpenSettings enabled:YES]];
    [menu addItem:[self makeMenuItem:@"关闭悬浮框" tag:Dismiss enabled:YES]];

    NSPoint point = [self convertPoint:event.locationInWindow fromView:nil];
    overlay_menu_open = true;
    [menu popUpMenuPositioningItem:nil atLocation:point inView:self];
    overlay_menu_open = false;
}

- (void)scrollWheel:(NSEvent *)event {
    if (_maxScroll <= 0.5) return;
    CGFloat dy = event.hasPreciseScrollingDeltas ? event.scrollingDeltaY : event.deltaY * 24.0;
    _scrollOffset = clamp(_scrollOffset - dy, 0, _maxScroll);
    _userScrolled = true;
    self.needsDisplay = YES;
}

static CGFloat vertical_ink_offset(NSAttributedString *text) {
    NSSize unbounded = NSMakeSize(CGFLOAT_MAX, CGFLOAT_MAX);
    NSRect ink = [text boundingRectWithSize:unbounded options:NSStringDrawingUsesDeviceMetrics];
    if (NSIsEmptyRect(ink)) return 0;
    NSRect line = [text boundingRectWithSize:unbounded options:0];
    // Attributed-string bounds grow upwards from the baseline; the overlay view is flipped.
    return NSMidY(ink) - NSMidY(line);
}

static void draw_label(NSString *string, NSRect rect, NSFont *font, NSColor *foreground) {
    NSDictionary *attrs = @{ NSFontAttributeName:font, NSForegroundColorAttributeName:foreground };
    NSAttributedString *label = [[NSAttributedString alloc] initWithString:string attributes:attrs];
    NSSize size = label.size;
    [label drawAtPoint:NSMakePoint(NSMidX(rect) - size.width / 2,
        NSMidY(rect) - size.height / 2 + vertical_ink_offset(label))];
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
        if (!NSIsEmptyRect(_loadingRect)) {
            [color(p.button, 1) setFill];
            [[NSBezierPath bezierPathWithRoundedRect:_loadingRect xRadius:4 yRadius:4] fill];
            CGFloat cx = NSMidX(_loadingRect);
            CGFloat cy = NSMidY(_loadingRect);
            CGFloat r = 4.3;
            [color(p.muted, 0.28) setStroke];
            NSBezierPath *track = [NSBezierPath bezierPathWithOvalInRect:NSMakeRect(cx - r, cy - r, r * 2, r * 2)];
            track.lineWidth = 1.3;
            [track stroke];
            double deg = fmod(NSProcessInfo.processInfo.systemUptime * 360.0, 360.0);
            [color(p.accent, 0.95) setStroke];
            NSBezierPath *arc = [NSBezierPath bezierPath];
            arc.lineWidth = 1.5;
            arc.lineCapStyle = NSLineCapStyleRound;
            [arc appendBezierPathWithArcWithCenter:NSMakePoint(cx, cy) radius:r
                startAngle:deg endAngle:deg + 220.0 clockwise:NO];
            [arc stroke];
        }
    }
    if (_style.status == Ready) {
        if (_style.read_only) {
            [color(p.button, 1) setFill];
            [[NSBezierPath bezierPathWithRoundedRect:_copyRect xRadius:4 yRadius:4] fill];
            CGFloat cx = NSMidX(_copyRect);
            CGFloat cy = NSMidY(_copyRect);
            if (_copiedFeedback) {
                [color(p.accent, 1) setStroke];
                NSBezierPath *check = [NSBezierPath bezierPath];
                check.lineWidth = 1.4;
                check.lineCapStyle = NSLineCapStyleRound;
                check.lineJoinStyle = NSLineJoinStyleRound;
                [check moveToPoint:NSMakePoint(cx - 3.5, cy + 0.3)];
                [check lineToPoint:NSMakePoint(cx - 1.0, cy + 2.8)];
                [check lineToPoint:NSMakePoint(cx + 3.8, cy - 2.6)];
                [check stroke];
            } else {
                [color(p.label, 1) setStroke];
                NSBezierPath *back = [NSBezierPath bezierPath];
                back.lineWidth = 1.1;
                [back moveToPoint:NSMakePoint(cx - 3.6, cy + 1.8)];
                [back lineToPoint:NSMakePoint(cx - 3.6, cy - 3.8)];
                [back lineToPoint:NSMakePoint(cx + 1.4, cy - 3.8)];
                [back stroke];
                NSBezierPath *front = [NSBezierPath bezierPathWithRoundedRect:NSMakeRect(cx - 1.4, cy - 1.6, 5.0, 5.6)
                    xRadius:1 yRadius:1];
                front.lineWidth = 1.1;
                [front stroke];
            }
        } else {
            [color(p.button, 1) setFill];
            [[NSBezierPath bezierPathWithRoundedRect:_useRect xRadius:4 yRadius:4] fill];
            draw_label(@"使用", _useRect, [NSFont systemFontOfSize:10 weight:NSFontWeightMedium], color(p.label, 1));
        }
    }
    draw_label(@"×", _closeRect, [NSFont systemFontOfSize:15], color(p.muted, 1));

    [NSGraphicsContext saveGraphicsState];
    NSRectClip(_textRect);
    if (_wrapsText) {
        CGFloat drawY = NSMinY(_textRect) - _scrollOffset + _textAlignmentOffset;
        [_text drawWithRect:NSMakeRect(NSMinX(_textRect), drawY, NSWidth(_textRect), _textSize.height + 1)
            options:NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading];
    } else {
        [_text drawAtPoint:NSMakePoint(NSMinX(_textRect) - fmax(0, _textSize.width - NSWidth(_textRect)),
            NSMidY(_textRect) - _textSize.height / 2 + _textAlignmentOffset)];
    }
    [NSGraphicsContext restoreGraphicsState];

    if (_maxScroll > 1.0 && NSHeight(_textRect) > 16.0) {
        CGFloat totalH = fmax(_textSize.height, NSHeight(_textRect) + 1.0);
        CGFloat thumbH = clamp((NSHeight(_textRect) / totalH) * NSHeight(_textRect), 16.0, NSHeight(_textRect));
        CGFloat thumbY = NSMinY(_textRect) + (_scrollOffset / _maxScroll) * (NSHeight(_textRect) - thumbH);
        [color(p.muted, _hover ? 0.45 : 0.25) setFill];
        [[NSBezierPath bezierPathWithRoundedRect:NSMakeRect(NSMaxX(_textRect) + 1.5, thumbY, 2.5, thumbH)
            xRadius:1.25 yRadius:1.25] fill];
    }
}

- (void)apply:(EchoOverlay)style language:(NSString *)language targetLang:(NSString *)targetLang appId:(NSString *)appId text:(NSString *)text font:(NSString *)fontName {
    bool resetScroll = !self.window.visible || style.read_only != _style.read_only
        || (style.status == Loading && _style.status != Loading);
    if (resetScroll) {
        _userScrolled = false;
        _copiedFeedback = false;
    }
    _style = style;
    _targetLang = targetLang;
    _appId = appId;
    _style.lines = style.status == Error ? 1
        : style.read_only ? (uint32_t)fmax(style.lines, 8)
        : clamp(style.lines, 1, 5);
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
    bool multiline = (_style.lines > 1 || style.read_only) && style.status != Error;
    if (!multiline) text = [[text componentsSeparatedByCharactersInSet:NSCharacterSet.newlineCharacterSet] componentsJoinedByString:@" "];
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
    bool loading = style.status == Loading;
    CGFloat actionW = ready ? (style.read_only ? 20 : 34) : (loading ? 20 : 0);
    CGFloat chrome = 7 + 6 + 6 + label + 6 + 6 + (actionW > 0 ? (actionW + 3) : 0) + 16 + 7;
    CGFloat widthLimit = fmin(680, NSWidth(screen));
    CGFloat minimumWidth = fmin(140, widthLimit);
    if (style.input_width > 0) {
        widthLimit = clamp(style.input_width, minimumWidth, widthLimit);
    }
    CGFloat width = clamp(ceil(_text.size.width) + chrome + 6, minimumWidth, widthLimit);
    // Keep all controls inside even when the anchor is narrower than the controls themselves.
    CGFloat layoutWidth = fmax(width, chrome + 16);
    CGFloat textWidth = layoutWidth - chrome;
    CGFloat padding = multiline ? 6 : 4;
    NSSize wrappedSize = multiline ? [_text boundingRectWithSize:NSMakeSize(textWidth, CGFLOAT_MAX)
        options:NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading].size : NSZeroSize;
    _wrapsText = multiline && wrappedSize.height > lineHeight;
    CGFloat viewport = lineHeight;
    if (_wrapsText) {
        _textSize = wrappedSize;
        _textSize.height = ceil(_textSize.height);
        viewport = clamp(_textSize.height, lineHeight, lineHeight * _style.lines);
        // Use a stable reference so the wrapped text does not move vertically between streamed updates.
        NSAttributedString *reference = [[NSAttributedString alloc] initWithString:@"国Hg" attributes:attributes];
        _textAlignmentOffset = vertical_ink_offset(reference);
    } else {
        _textSize = _text.size;
        _textAlignmentOffset = vertical_ink_offset(_text);
    }
    _maxScroll = _wrapsText ? fmax(0, _textSize.height - viewport) : 0;
    if (_maxScroll <= 0.5) {
        _scrollOffset = 0;
    } else if (_userScrolled) {
        _scrollOffset = clamp(_scrollOffset, 0, _maxScroll);
    } else {
        _scrollOffset = style.read_only ? 0 : _maxScroll;
    }

    CGFloat heightCap = style.read_only ? 320 : 260;
    CGFloat height = clamp(viewport + padding * 2, 32, heightCap);
    CGFloat row = _wrapsText ? padding : (height - 19) / 2;
    _languageRect = NSMakeRect(19, row, label, 19);
    _closeRect = NSMakeRect(layoutWidth - 23, row, 16, 19);
    _useRect = (ready && !style.read_only) ? NSMakeRect(NSMinX(_closeRect) - actionW - 3, row + 1, actionW, 17) : NSZeroRect;
    _copyRect = (ready && style.read_only) ? NSMakeRect(NSMinX(_closeRect) - actionW - 3, row + 1, actionW, 17) : NSZeroRect;
    _loadingRect = loading ? NSMakeRect(NSMinX(_closeRect) - actionW - 3, row + 1, actionW, 17) : NSZeroRect;
    _textRect = NSMakeRect(NSMaxX(_languageRect) + 6, _wrapsText ? padding : (height - viewport) / 2,
        textWidth, viewport);

    NSRect frame;
    if (style.read_only && !style.pinned) {
        NSRect selection = a.width > 0 ? NSMakeRect(a.x, top - a.y - a.height, a.width, a.height)
            : NSMakeRect(point.x, point.y, 1, 1);
        frame = selection_panel_frame(selection, NSMakeSize(width, height), screen);
    } else {
        CGFloat x = a.width > 0 || style.pinned ? a.x : point.x - width / 2;
        CGFloat y = (a.width > 0 || style.pinned ? top - a.y : point.y) - height;
        if (!style.pinned) {
            y += height + 8;
            if (y + height > NSMaxY(screen)) y = y - height - a.height - 16;
        }
        frame = clamped_frame(NSMakeRect(x, y, width, height), screen);
    }
    if (_dragging) frame.origin = self.window.frame.origin;
    [self.window setFrame:frame display:NO];
    [self setBoundsSize:NSMakeSize(layoutWidth, height)];
    _hover = NSPointInRect(NSEvent.mouseLocation, frame);
    _opacity = clamp(style.opacity / 100.0, 0.25, 1);
    self.window.alphaValue = _hover ? 1 : _opacity;
    self.needsDisplay = YES;
    [self.window orderFrontRegardless];

    if (style.status == Loading && !_timer) {
        __weak EchoOverlayView *view = self;
        _timer = [NSTimer timerWithTimeInterval:1.0 / 30 repeats:YES block:^(__unused NSTimer *timer) {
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

bool echo_overlay_is_visible_and_outside(double cg_x, double cg_y) {
    if (!panel || !panel.visible || overlay_menu_open) {
        return false;
    }
    NSPoint point = NSMakePoint(cg_x, desktop_top() - cg_y);
    return !NSPointInRect(point, panel.frame);
}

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
        NSString *targetLang = overlay->target_lang ? [NSString stringWithUTF8String:overlay->target_lang] : @"";
        NSString *font = [NSString stringWithUTF8String:overlay->font];
        NSString *appId = overlay->app_id ? [NSString stringWithUTF8String:overlay->app_id] : @"";
        EchoOverlay style = *overlay;
        style.text = style.language = style.target_lang = style.font = style.app_id = NULL;
        dispatch_async(dispatch_get_main_queue(), ^{
            ++visibility_generation;
            if (style.status == Ready && !style.read_only && appId.length) {
                os_log_debug(OS_LOG_DEFAULT, "EchoType editor translation ready: %{public}@", appId);
            }
            [content apply:style language:language targetLang:targetLang appId:appId text:text font:font];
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
