#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <Carbon/Carbon.h>
#import <limits.h>
#include "macos_native.h"

static const int64_t SyntheticEvent = 0x4543484f;

static id attribute(AXUIElementRef element, CFStringRef name) {
    if (!element) return nil;
    CFTypeRef value = NULL;
    if (AXUIElementCopyAttributeValue(element, name, &value) != kAXErrorSuccess) return nil;
    return CFBridgingRelease(value);
}

static AXUIElementRef ax_element(id value) {
    CFTypeRef ref = (__bridge CFTypeRef)value;
    return ref && CFGetTypeID(ref) == AXUIElementGetTypeID() ? (AXUIElementRef)ref : NULL;
}

static NSString *string_attribute(AXUIElementRef element, CFStringRef name) {
    id value = attribute(element, name);
    if ([value isKindOfClass:NSAttributedString.class]) return [value string];
    return [value isKindOfClass:NSString.class] ? value : nil;
}

static bool is_secure(AXUIElementRef element) {
    return [string_attribute(element, kAXSubroleAttribute) isEqualToString:@"AXSecureTextField"]
        || [string_attribute(element, kAXRoleAttribute) isEqualToString:@"AXSecureTextField"]
        || [attribute(element, CFSTR("AXProtectedContent")) isEqual:@YES];
}

static bool ax_value(id object, AXValueType type, void *out) {
    CFTypeRef ref = (__bridge CFTypeRef)object;
    return ref && CFGetTypeID(ref) == AXValueGetTypeID()
        && AXValueGetType((AXValueRef)ref) == type
        && AXValueGetValue((AXValueRef)ref, type, out);
}

static EchoRect bounds(AXUIElementRef element) {
    CGPoint point;
    CGSize size;
    if (!ax_value(attribute(element, kAXPositionAttribute), kAXValueCGPointType, &point)
        || !ax_value(attribute(element, kAXSizeAttribute), kAXValueCGSizeType, &size)
        || !isfinite(point.x) || !isfinite(point.y) || !isfinite(size.width) || !isfinite(size.height)
        || fabs(point.x) > INT_MAX || fabs(point.y) > INT_MAX
        || size.width < 1 || size.height < 1 || size.width > INT_MAX || size.height > INT_MAX) {
        return (EchoRect){0};
    }
    return (EchoRect){lround(point.x), lround(point.y), lround(size.width), lround(size.height)};
}

static id focused_element(pid_t pid) {
    if (pid <= 0 || pid == getpid()) return nil;
    AXUIElementRef app = AXUIElementCreateApplication(pid);
    AXUIElementSetMessagingTimeout(app, 0.15f);
    id focused = attribute(app, kAXFocusedUIElementAttribute);
    CFRelease(app);
    if (ax_element(focused)) AXUIElementSetMessagingTimeout(ax_element(focused), 0.15f);
    return focused;
}

static NSArray *ancestors(id focus) {
    NSMutableArray *chain = [NSMutableArray array];
    for (id node = focus; ax_element(node) && chain.count < 5; ) {
        [chain addObject:node];
        id parent = attribute(ax_element(node), kAXParentAttribute);
        if (!parent || [chain containsObject:parent]) break;
        node = parent;
    }
    return chain;
}

static bool secure_chain(NSArray *chain) {
    if (IsSecureEventInputEnabled()) return true;
    for (id node in chain) {
        if (is_secure(ax_element(node))) return true;
    }
    return false;
}

static bool settable(AXUIElementRef element, CFStringRef name) {
    Boolean can_set = false;
    return AXUIElementIsAttributeSettable(element, name, &can_set) == kAXErrorSuccess && can_set;
}

static bool text_control(AXUIElementRef element) {
    NSString *role = string_attribute(element, kAXRoleAttribute);
    if ([attribute(element, CFSTR("AXEditable")) isEqual:@NO]
        || [attribute(element, kAXEnabledAttribute) isEqual:@NO]) return false;
    if ([role isEqualToString:@"AXTextField"] || [role isEqualToString:@"AXTextArea"]
        || [role isEqualToString:@"AXSearchField"] || [role isEqualToString:@"AXComboBox"]) {
        return true;
    }
    return [attribute(element, CFSTR("AXEditable")) isEqual:@YES]
        || (settable(element, kAXValueAttribute) && settable(element, kAXSelectedTextRangeAttribute));
}

static id editable_node(NSArray *chain) {
    for (id node in chain) {
        if (text_control(ax_element(node))) return node;
    }
    return nil;
}

static bool can_use_clipboard(id focus, id editor) {
    if (editor || !focus) return true;
    NSString *role = string_attribute(ax_element(focus), kAXRoleAttribute);
    // Custom-drawn editors often expose only their container.
    return !role || [@[@"AXUnknown", @"AXGroup", @"AXLayoutArea", @"AXWebArea",
                       @"AXScrollArea", @"AXWindow", @"AXApplication"] containsObject:role];
}

static NSString *clean_text(NSString *text) {
    if (!text) return nil;
    NSCharacterSet *invisible = [NSCharacterSet characterSetWithCharactersInString:
        [NSString stringWithFormat:@"%C\u200b\ufeff\ufffc", (unichar)0]];
    return [[text componentsSeparatedByCharactersInSet:invisible] componentsJoinedByString:@""];
}

static bool still_focused(pid_t pid, id focused) {
    return NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier == pid
        && !IsSecureEventInputEnabled()
        && (focused ? [focused isEqual:focused_element(pid)] : !focused_element(pid));
}

static bool post_command(pid_t pid, CGKeyCode key) {
    CGEventRef down = CGEventCreateKeyboardEvent(NULL, key, true);
    CGEventRef up = CGEventCreateKeyboardEvent(NULL, key, false);
    if (!down || !up) {
        if (down) CFRelease(down);
        if (up) CFRelease(up);
        return false;
    }
    CGEventSetFlags(down, kCGEventFlagMaskCommand);
    CGEventSetFlags(up, kCGEventFlagMaskCommand);
    CGEventSetIntegerValueField(down, kCGEventSourceUserData, SyntheticEvent);
    CGEventSetIntegerValueField(up, kCGEventSourceUserData, SyntheticEvent);
    CGEventPostToPid(pid, down);
    CGEventPostToPid(pid, up);
    CFRelease(down);
    CFRelease(up);
    return true;
}

static NSArray<NSPasteboardItem *> *snapshot(NSPasteboard *board) {
    NSMutableArray *items = [NSMutableArray array];
    for (NSPasteboardItem *item in board.pasteboardItems) {
        NSPasteboardItem *backed_up = [[NSPasteboardItem alloc] init];
        for (NSPasteboardType type in item.types) {
            NSData *data = [item dataForType:type];
            if (!data || ![backed_up setData:data forType:type]) return nil;
        }
        [items addObject:backed_up];
    }
    return items;
}

static NSString *clipboard_edit(pid_t pid, id focus, NSString *translation, bool select_all) {
    if (!CGPreflightPostEventAccess()) return nil;
    NSPasteboard *board = NSPasteboard.generalPasteboard;
    NSInteger original = board.changeCount;
    NSArray *saved = snapshot(board);
    if (!saved || original != board.changeCount) return nil;
    if (select_all) {
        if (!still_focused(pid, focus) || !post_command(pid, kVK_ANSI_A)) return nil;
        [NSThread sleepForTimeInterval:0.055];
        if (original != board.changeCount || !still_focused(pid, focus)) return nil;
    } else if (NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier != pid
        || IsSecureEventInputEnabled()) {
        return nil;
    }

    NSInteger restore_if_count = original;
    NSString *result = nil;
    if (translation) {
        [board clearContents];
        NSPasteboardItem *temporary = [[NSPasteboardItem alloc] init];
        [temporary setString:translation forType:NSPasteboardTypeString];
        [temporary setString:@"" forType:@"org.nspasteboard.TransientType"];
        [temporary setString:@"" forType:@"org.nspasteboard.ConcealedType"];
        bool written = [board writeObjects:@[temporary]];
        restore_if_count = board.changeCount;
        if (written && still_focused(pid, focus) && post_command(pid, kVK_ANSI_V)) {
            // Let the target dispatch the paste command before restoring the data.
            [NSThread sleepForTimeInterval:0.30];
            result = translation;
        }
    } else if (post_command(pid, kVK_ANSI_C)) {
        for (unsigned attempt = 0; attempt < 35; ++attempt) {
            [NSThread sleepForTimeInterval:0.012];
            NSInteger current = board.changeCount;
            if (current != original) {
                if (!select_all || still_focused(pid, focus)) {
                    restore_if_count = current;
                    result = [board stringForType:NSPasteboardTypeString];
                }
                break;
            }
            if (select_all && !still_focused(pid, focus)) break;
        }
    }

    // A clipboard write during the transaction belongs to the user.
    if (restore_if_count != original && board.changeCount == restore_if_count) {
        [board clearContents];
        if (saved.count) [board writeObjects:saved];
    }
    return result;
}

bool echo_ax_trusted(void) {
    return AXIsProcessTrusted();
}

bool echo_request_accessibility(void) {
    @autoreleasepool {
        NSDictionary *options = @{(__bridge id)kAXTrustedCheckOptionPrompt: @YES};
        return AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)options);
    }
}

bool echo_input_monitoring(void) {
    return CGPreflightListenEventAccess();
}

void echo_request_input_monitoring(void) {
    CGRequestListenEventAccess();
}

bool echo_system_dark(void) {
    @autoreleasepool {
        return [[NSUserDefaults.standardUserDefaults stringForKey:@"AppleInterfaceStyle"]
            isEqualToString:@"Dark"];
    }
}

bool echo_read_input(EchoInput *out, bool copy) {
    @autoreleasepool {
        if (!AXIsProcessTrusted()) return false;
        NSRunningApplication *app = NSWorkspace.sharedWorkspace.frontmostApplication;
        pid_t pid = app.processIdentifier;
        if (pid <= 0) return false;
        id focus = focused_element(pid);
        NSArray *chain = ancestors(focus);
        out->secure = secure_chain(chain);
        id editor = out->secure ? nil : editable_node(chain);
        NSString *app_id = app.bundleIdentifier ?: app.localizedName ?: @"";
        if (pid == getpid()) app_id = @"com.echotype.app";
        AXUIElementRef anchor = ax_element(editor ?: focus);
        out->rect = bounds(anchor);
        if (out->rect.width == 0 && pid != getpid()) {
            AXUIElementRef ax_app = AXUIElementCreateApplication(pid);
            AXUIElementSetMessagingTimeout(ax_app, 0.15f);
            id window = attribute(ax_app, kAXFocusedWindowAttribute);
            out->rect = bounds(ax_element(window));
            CFRelease(ax_app);
        }
        NSString *text = nil;
        NSString *placeholder = nil;
        if (pid != getpid() && !out->secure && !IsSecureEventInputEnabled()) {
            if (copy) {
                if (can_use_clipboard(focus, editor)) text = clipboard_edit(pid, focus, nil, true);
                if (!text.length) return false;
            } else {
                text = string_attribute(ax_element(editor), kAXValueAttribute);
                placeholder = string_attribute(ax_element(editor), kAXPlaceholderValueAttribute);
                if (placeholder.length && [text isEqualToString:placeholder]) text = @"";
            }
        }
        out->editable = editor != nil || (copy && text != nil);
        out->app_id = strdup(app_id.UTF8String);
        out->text = text ? strdup(clean_text(text).UTF8String) : NULL;
        out->placeholder = placeholder ? strdup(clean_text(placeholder).UTF8String) : NULL;
        return true;
    }
}

bool echo_read_selection(EchoInput *out) {
    @autoreleasepool {
        if (!AXIsProcessTrusted() || IsSecureEventInputEnabled()) return false;
        NSRunningApplication *app = NSWorkspace.sharedWorkspace.frontmostApplication;
        pid_t pid = app.processIdentifier;
        if (pid <= 0 || pid == getpid()) return false;
        id focus = focused_element(pid);
        NSArray *chain = ancestors(focus);
        if (secure_chain(chain)) return false;

        NSString *app_id = app.bundleIdentifier ?: app.localizedName ?: @"";
        NSString *text = nil;
        for (id node in chain) {
            NSString *selected = string_attribute(ax_element(node), kAXSelectedTextAttribute);
            if (selected.length) {
                text = selected;
                break;
            }
        }
        if (!text.length) {
            text = clipboard_edit(pid, focus, nil, false);
        }
        NSString *cleaned = clean_text(text);
        if (!cleaned || ![cleaned stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].length) {
            return false;
        }

        CGFloat top = NSMaxY(NSScreen.screens.firstObject.frame);
        NSPoint mouse = NSEvent.mouseLocation;
        out->rect = (EchoRect){lround(mouse.x - 160), lround(top - mouse.y - 22), 320, 30};
        out->secure = false;
        out->editable = false;
        out->app_id = strdup(app_id.UTF8String);
        out->text = strdup(cleaned.UTF8String);
        out->placeholder = NULL;
        return true;
    }
}

bool echo_copy_clipboard(const uint8_t *text, size_t length) {
    @autoreleasepool {
        NSString *value = [[NSString alloc] initWithBytes:text length:length encoding:NSUTF8StringEncoding];
        if (!value) return false;
        NSPasteboard *board = NSPasteboard.generalPasteboard;
        [board clearContents];
        return [board setString:value forType:NSPasteboardTypeString];
    }
}

void echo_free_input(EchoInput *input) {
    free(input->app_id);
    free(input->text);
    free(input->placeholder);
}

bool echo_replace_input(const uint8_t *text, size_t length,
                        const uint8_t *expected, size_t expected_length, const char *expected_app) {
    @autoreleasepool {
        if (!AXIsProcessTrusted() || IsSecureEventInputEnabled()) return false;
        NSRunningApplication *app = NSWorkspace.sharedWorkspace.frontmostApplication;
        pid_t pid = app.processIdentifier;
        if (pid <= 0 || pid == getpid()) return false;
        NSString *appID = app.bundleIdentifier ?: app.localizedName;
        if (expected_app && ![appID isEqualToString:[NSString stringWithUTF8String:expected_app]]) return false;
        id focus = focused_element(pid);
        NSArray *chain = ancestors(focus);
        if (secure_chain(chain)) return false;
        id editor = editable_node(chain);
        AXUIElementRef element = ax_element(editor);
        NSString *translation = [[NSString alloc] initWithBytes:text length:length
            encoding:NSUTF8StringEncoding];
        if (!translation || !still_focused(pid, focus)) return false;
        NSString *value = string_attribute(element, kAXValueAttribute);
        NSString *original = expected ? [[NSString alloc] initWithBytes:expected
            length:expected_length encoding:NSUTF8StringEncoding] : nil;
        if (original && value && ![clean_text(value) isEqualToString:original]) return false;
        if (element && (!original || value) && settable(element, kAXValueAttribute)
            && still_focused(pid, focus) && AXUIElementSetAttributeValue(element, kAXValueAttribute,
                (__bridge CFStringRef)translation) == kAXErrorSuccess) {
            return true;
        }
        if (!can_use_clipboard(focus, editor)) return false;
        if (original && !value) {
            NSString *copied = clipboard_edit(pid, focus, nil, true);
            if (![clean_text(copied) isEqualToString:original]) return false;
        }
        return clipboard_edit(pid, focus, translation, true) != nil;
    }
}

@interface EchoWatcher : NSObject
@property(nonatomic) EchoSignalCallback signal;
@property(nonatomic) AXObserverRef observer;
@property(nonatomic) AXUIElementRef application;
@property(nonatomic) CFMachPortRef tap;
@property(nonatomic) pid_t pid;
@property(nonatomic, strong) id focus;
@property(nonatomic, strong) id editor;
@property(nonatomic) bool composing;
@property(nonatomic) bool marked_supported;
@property(nonatomic) bool secure;
@property(nonatomic) bool trusted;
@property(nonatomic) bool ctrl_down;
@property(nonatomic) bool ctrl_dirty;
@property(nonatomic) NSTimeInterval ctrl_down_at;
@property(nonatomic) NSUInteger ime_generation;
- (void)refreshApplication;
- (void)refreshFocus;
- (void)textChanged:(enum EchoSignal)signal;
- (void)keyboard:(CGKeyCode)key flags:(CGEventFlags)flags;
- (void)flagsChanged:(CGEventFlags)flags;
- (void)endComposition;
@end

static EchoWatcher *watcher;

static bool has_marked_text(AXUIElementRef element, bool *supported) {
    CFRange range;
    *supported = ax_value(attribute(element, CFSTR("AXMarkedTextRange")), kAXValueCFRangeType, &range);
    return *supported && range.location >= 0 && range.length > 0;
}

static bool cjk_input_mode(void) {
    TISInputSourceRef source = TISCopyCurrentKeyboardInputSource();
    if (!source) return false;
    NSArray *languages = (__bridge NSArray *)TISGetInputSourceProperty(source, kTISPropertyInputSourceLanguages);
    NSNumber *ascii = (__bridge NSNumber *)TISGetInputSourceProperty(source, kTISPropertyInputSourceIsASCIICapable);
    bool cjk = false;
    if (!ascii.boolValue) {
        for (NSString *language in languages) {
            if ([language hasPrefix:@"zh"] || [language hasPrefix:@"ja"] || [language hasPrefix:@"ko"]) {
                cjk = true;
                break;
            }
        }
    }
    CFRelease(source);
    return cjk;
}

static void ax_notification(AXObserverRef observer, AXUIElementRef element, CFStringRef name, void *data) {
    (void)observer;
    (void)element;
    EchoWatcher *watch = (__bridge EchoWatcher *)data;
    if (CFEqual(name, kAXFocusedUIElementChangedNotification)
        || CFEqual(name, kAXFocusedWindowChangedNotification)
        || CFEqual(name, kAXUIElementDestroyedNotification)) {
        [watch refreshFocus];
    } else {
        [watch textChanged:CFEqual(name, kAXValueChangedNotification) ? EchoValue : EchoSelection];
    }
}

static CGEventRef key_event(CGEventTapProxy proxy, CGEventType type, CGEventRef event, void *data) {
    (void)proxy;
    EchoWatcher *watch = (__bridge EchoWatcher *)data;
    if (type == kCGEventTapDisabledByTimeout || type == kCGEventTapDisabledByUserInput) {
        if (watch.tap) CGEventTapEnable(watch.tap, true);
        return event;
    }
    if (type == kCGEventLeftMouseDown || type == kCGEventRightMouseDown || type == kCGEventScrollWheel) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (watch.ctrl_down) watch.ctrl_dirty = true;
        });
        if (type != kCGEventScrollWheel) {
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 60 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
                [watch refreshFocus];
            });
        }
    } else if (type == kCGEventFlagsChanged && !IsSecureEventInputEnabled()
        && CGEventGetIntegerValueField(event, kCGEventSourceUserData) != SyntheticEvent) {
        CGEventFlags flags = CGEventGetFlags(event);
        dispatch_async(dispatch_get_main_queue(), ^{ [watch flagsChanged:flags]; });
    } else if (type == kCGEventKeyDown && !IsSecureEventInputEnabled()
        && CGEventGetIntegerValueField(event, kCGEventSourceUserData) != SyntheticEvent) {
        CGKeyCode key = (CGKeyCode)CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode);
        CGEventFlags flags = CGEventGetFlags(event);
        dispatch_async(dispatch_get_main_queue(), ^{ [watch keyboard:key flags:flags]; });
    }
    return event;
}

@implementation EchoWatcher

- (void)observe:(AXUIElementRef)element notification:(CFStringRef)name {
    if (_observer && element) {
        AXObserverAddNotification(_observer, element, name, (__bridge void *)self);
    }
}

- (void)observeEditor:(AXUIElementRef)editor enable:(bool)enable {
    if (!editor || !_observer) return;
    CFStringRef names[] = { kAXValueChangedNotification, kAXSelectedTextChangedNotification,
        kAXUIElementDestroyedNotification };
    for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); ++i) {
        if (enable) [self observe:editor notification:names[i]];
        else AXObserverRemoveNotification(_observer, editor, names[i]);
    }
}

- (void)refreshApplication {
    bool trusted = AXIsProcessTrusted();
    pid_t pid = NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier;
    if (_pid == pid && _trusted == trusted) return;
    [self endComposition];
    if (_observer) {
        CFRunLoopRemoveSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(_observer), kCFRunLoopCommonModes);
        CFRelease(_observer);
        _observer = NULL;
    }
    if (_application) {
        CFRelease(_application);
        _application = NULL;
    }
    _editor = nil;
    _focus = nil;
    _secure = false;
    _trusted = trusted;
    _pid = pid;
    if (trusted && pid > 0 && pid != getpid()) {
        _application = AXUIElementCreateApplication(pid);
        AXUIElementSetMessagingTimeout(_application, 0.15f);
        if (AXObserverCreate(pid, ax_notification, &_observer) == kAXErrorSuccess) {
            [self observe:_application notification:kAXFocusedUIElementChangedNotification];
            [self observe:_application notification:kAXFocusedWindowChangedNotification];
            CFRunLoopAddSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(_observer), kCFRunLoopCommonModes);
        }
    }
    _signal(EchoForeground);
    [self refreshFocus];
}

- (void)refreshFocus {
    if (!_trusted || _pid == getpid()) return;
    id focus = focused_element(_pid);
    if ((!focus && !_focus) || [focus isEqual:_focus]) return;
    [self endComposition];
    [self observeEditor:ax_element(_editor) enable:false];
    _focus = focus;
    NSArray *chain = ancestors(focus);
    _secure = secure_chain(chain);
    _marked_supported = false;
    _editor = _secure ? nil : editable_node(chain);
    [self observeEditor:ax_element(_editor) enable:true];
    _signal(EchoFocus);
}

- (void)endComposition {
    ++_ime_generation;
    if (_composing) {
        _composing = false;
        _signal(EchoImeEnd);
    }
}

- (void)markComposition {
    _signal(_composing ? EchoImeChange : EchoImeStart);
    _composing = true;
}

- (void)textChanged:(enum EchoSignal)signal {
    if (_secure || IsSecureEventInputEnabled()) return;
    bool supported;
    if (has_marked_text(ax_element(_editor), &supported)) {
        _marked_supported = true;
        [self markComposition];
        return;
    }
    if (supported || _marked_supported || signal == EchoValue) [self endComposition];
    _signal(signal);
}

- (void)flagsChanged:(CGEventFlags)flags {
    if (IsSecureEventInputEnabled()) {
        _ctrl_down = false;
        _ctrl_dirty = false;
        return;
    }
    bool ctrl = (flags & kCGEventFlagMaskControl) != 0;
    bool other = (flags & (kCGEventFlagMaskCommand | kCGEventFlagMaskAlternate | kCGEventFlagMaskShift)) != 0;
    if (ctrl) {
        if (!_ctrl_down) {
            _ctrl_down = true;
            _ctrl_dirty = other;
            _ctrl_down_at = NSProcessInfo.processInfo.systemUptime;
        } else if (other) {
            _ctrl_dirty = true;
        }
    } else if (_ctrl_down) {
        _ctrl_down = false;
        bool dirty = _ctrl_dirty || other;
        _ctrl_dirty = false;
        NSTimeInterval elapsed = NSProcessInfo.processInfo.systemUptime - _ctrl_down_at;
        if (!dirty && elapsed <= 0.35 && _pid != getpid()) {
            _signal(EchoCtrlTap);
        }
    }
}

- (void)keyboard:(CGKeyCode)key flags:(CGEventFlags)flags {
    if (_ctrl_down) _ctrl_dirty = true;
    if (!_trusted || _pid == getpid() || _secure || IsSecureEventInputEnabled()) return;
    bool command = (flags & kCGEventFlagMaskCommand) != 0;
    bool modified = (flags & (kCGEventFlagMaskCommand | kCGEventFlagMaskAlternate | kCGEventFlagMaskControl)) != 0;
    bool enter = key == kVK_Return || key == kVK_ANSI_KeypadEnter;
    if (enter && (modified || (flags & kCGEventFlagMaskShift))) {
        // Registered global shortcuts are handled by Tauri. Shift+Enter can insert a line break.
        if (!modified) _signal(EchoKey);
        return;
    }
    bool escape = key == kVK_Escape;
    bool deletion = key == kVK_Delete || key == kVK_ForwardDelete
        || (command && (key == kVK_ANSI_X || key == kVK_ANSI_Z));
    if (_composing && (enter || escape || key == kVK_Space || key == kVK_ANSI_0
        || key == kVK_ANSI_1 || key == kVK_ANSI_2 || key == kVK_ANSI_3
        || key == kVK_ANSI_4 || key == kVK_ANSI_5 || key == kVK_ANSI_6
        || key == kVK_ANSI_7 || key == kVK_ANSI_8 || key == kVK_ANSI_9)) {
        NSUInteger generation = ++_ime_generation;
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 65 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
            if (self.ime_generation != generation) return;
            bool supported;
            if (has_marked_text(ax_element(self.editor), &supported)) [self markComposition];
            else [self endComposition];
        });
        return;
    }
    // These ranges follow the HIToolbox virtual key table, independently of keyboard layout.
    bool letter = key <= kVK_ANSI_V || (key >= kVK_ANSI_B && key <= kVK_ANSI_T)
        || key == kVK_ANSI_O || key == kVK_ANSI_U || key == kVK_ANSI_I || key == kVK_ANSI_P
        || key == kVK_ANSI_L || key == kVK_ANSI_J || key == kVK_ANSI_K
        || key == kVK_ANSI_N || key == kVK_ANSI_M;
    if (!modified && letter && cjk_input_mode()) {
        [self markComposition];
        NSUInteger generation = ++_ime_generation;
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 1200 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
            if (self.ime_generation != generation) return;
            bool supported;
            if (!has_marked_text(ax_element(self.editor), &supported)) [self endComposition];
        });
    }
    _signal(escape ? EchoEscape : enter ? EchoEnter : deletion ? EchoDelete : EchoKey);
}

- (void)refreshTap {
    if (!CGPreflightListenEventAccess()) return;
    if (!_tap) {
        CGEventMask mask = CGEventMaskBit(kCGEventKeyDown) | CGEventMaskBit(kCGEventFlagsChanged)
            | CGEventMaskBit(kCGEventLeftMouseDown) | CGEventMaskBit(kCGEventRightMouseDown)
            | CGEventMaskBit(kCGEventScrollWheel);
        _tap = CGEventTapCreate(kCGSessionEventTap, kCGHeadInsertEventTap, kCGEventTapOptionListenOnly,
            mask, key_event, (__bridge void *)self);
        if (!_tap) return;
        CFRunLoopSourceRef source = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, _tap, 0);
        CFRunLoopAddSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
        CFRelease(source);
    }
    if (!CGEventTapIsEnabled(_tap)) CGEventTapEnable(_tap, true);
}

@end

void echo_watch(EchoSignalCallback callback) {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (watcher) return;
        watcher = [EchoWatcher new];
        watcher.signal = callback;
        [NSWorkspace.sharedWorkspace.notificationCenter
            addObserverForName:NSWorkspaceDidActivateApplicationNotification object:nil
            queue:NSOperationQueue.mainQueue usingBlock:^(__unused NSNotification *note) {
                [watcher refreshApplication];
            }];
        [NSDistributedNotificationCenter.defaultCenter
            addObserverForName:(__bridge NSString *)kTISNotifySelectedKeyboardInputSourceChanged object:nil
            queue:NSOperationQueue.mainQueue usingBlock:^(__unused NSNotification *note) {
                [watcher endComposition];
            }];
        NSTimer *timer = [NSTimer timerWithTimeInterval:1 repeats:YES block:^(__unused NSTimer *tick) {
            [watcher refreshApplication];
            [watcher refreshTap];
        }];
        [NSRunLoop.mainRunLoop addTimer:timer forMode:NSRunLoopCommonModes];
        [watcher refreshApplication];
        [watcher refreshTap];
    });
}
