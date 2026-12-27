#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <Carbon/Carbon.h>
#import <os/log.h>
#import <IOKit/hidsystem/IOLLEvent.h>
#import <limits.h>
#include <stdatomic.h>
#include "macos_native.h"

static const int64_t SyntheticEvent = 0x4543484f;
static _Atomic uint64_t input_generation;
static bool held_keys[128];

static bool still_focused(pid_t pid, id focused);

static bool selection_is_current(pid_t pid, id focus, uint64_t generation) {
    return atomic_load_explicit(&input_generation, memory_order_relaxed) == generation
        && still_focused(pid, focus)
        && atomic_load_explicit(&input_generation, memory_order_relaxed) == generation;
}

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

static EchoRect screen_rect(CGRect rect) {
    CGPoint point = rect.origin;
    CGSize size = rect.size;
    if (!isfinite(point.x) || !isfinite(point.y) || !isfinite(size.width) || !isfinite(size.height)
        || fabs(point.x) > INT_MAX || fabs(point.y) > INT_MAX
        || size.width < 1 || size.height < 1 || size.width > INT_MAX || size.height > INT_MAX) {
        return (EchoRect){0};
    }
    return (EchoRect){lround(point.x), lround(point.y), lround(size.width), lround(size.height)};
}

static EchoRect bounds(AXUIElementRef element) {
    CGPoint point;
    CGSize size;
    if (!ax_value(attribute(element, kAXPositionAttribute), kAXValueCGPointType, &point)
        || !ax_value(attribute(element, kAXSizeAttribute), kAXValueCGSizeType, &size)) {
        return (EchoRect){0};
    }
    return screen_rect((CGRect){point, size});
}

static EchoRect bounds_for_selection(AXUIElementRef element, id range, CFStringRef name) {
    if (!range) return (EchoRect){0};
    CFTypeRef value = NULL;
    AXError result = AXUIElementCopyParameterizedAttributeValue(element, name,
        (__bridge CFTypeRef)range, &value);
    id bounds = CFBridgingRelease(value);
    CGRect rect;
    if (result != kAXErrorSuccess || !ax_value(bounds, kAXValueCGRectType, &rect)) {
        return (EchoRect){0};
    }
    EchoRect anchor = screen_rect(rect);
    if (!anchor.width) return anchor;
    NSArray<NSScreen *> *screens = NSScreen.screens;
    CGFloat top = NSMaxY(screens.firstObject.frame);
    NSRect selection = NSMakeRect(rect.origin.x, top - CGRectGetMaxY(rect), rect.size.width, rect.size.height);
    for (NSScreen *screen in screens) {
        if (NSIntersectsRect(screen.frame, selection)) return anchor;
    }
    return (EchoRect){0};
}

static EchoRect selection_bounds(AXUIElementRef element) {
    id range = attribute(element, kAXSelectedTextRangeAttribute);
    CFRange numeric_range;
    if (ax_value(range, kAXValueCFRangeType, &numeric_range)
        && numeric_range.location >= 0 && numeric_range.length > 0) {
        EchoRect rect = bounds_for_selection(element, range, kAXBoundsForRangeParameterizedAttribute);
        if (rect.width > 0) return rect;
    }

    // Web content can expose a selection as text markers instead of character offsets.
    return bounds_for_selection(element, attribute(element, CFSTR("AXSelectedTextMarkerRange")),
        CFSTR("AXBoundsForTextMarkerRange"));
}

static id focused_element(pid_t pid) {
    if (pid <= 0 || (pid == getpid() && [NSThread isMainThread])) return nil;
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

// Some Chromium contenteditable fields expose text via the range API only.
static NSString *editor_text(AXUIElementRef editor) {
    if (!editor) return nil;
    id raw = attribute(editor, kAXValueAttribute);
    NSString *value = [raw isKindOfClass:NSAttributedString.class] ? [raw string]
        : [raw isKindOfClass:NSString.class] ? raw : nil;
    if (value.length) return value;

    NSNumber *count = attribute(editor, kAXNumberOfCharactersAttribute);
    if (![count isKindOfClass:NSNumber.class] || count.integerValue <= 0) return value;
    CFRange range = CFRangeMake(0, count.integerValue);
    AXValueRef parameter = AXValueCreate(kAXValueCFRangeType, &range);
    if (!parameter) return value;
    CFTypeRef result = NULL;
    AXError error = AXUIElementCopyParameterizedAttributeValue(editor,
        kAXStringForRangeParameterizedAttribute, parameter, &result);
    CFRelease(parameter);
    id text = CFBridgingRelease(result);
    return error == kAXErrorSuccess && [text isKindOfClass:NSString.class] ? text : value;
}

static id editable_node(NSArray *chain) {
    for (id node in chain) {
        if (text_control(ax_element(node))) return node;
    }
    return nil;
}

static bool may_hide_editor(id focus) {
    NSString *role = string_attribute(ax_element(focus), kAXRoleAttribute);
    // Custom-drawn editors often expose only their container.
    return !role || [@[@"AXUnknown", @"AXGroup", @"AXLayoutArea", @"AXWebArea",
                       @"AXScrollArea", @"AXWindow", @"AXApplication"] containsObject:role];
}

static bool can_use_clipboard(id focus, id editor) {
    return editor || may_hide_editor(focus);
}

static void request_editor_accessibility(AXUIElementRef app, NSString *app_id) {
    // Reading the application role wakes some web rendering engines.
    attribute(app, kAXRoleAttribute);
    AXError manual = AXUIElementSetAttributeValue(app, CFSTR("AXManualAccessibility"), kCFBooleanTrue);
    if (manual == kAXErrorSuccess) {
        os_log_debug(OS_LOG_DEFAULT, "EchoType accessibility fallback: %{public}@ manual=%d",
            app_id, (int)manual);
        return;
    }

    // Some renderers handle this setter even when they report that it is unimplemented.
    AXError enhanced = AXUIElementSetAttributeValue(app, CFSTR("AXEnhancedUserInterface"), kCFBooleanTrue);
    os_log_debug(OS_LOG_DEFAULT, "EchoType accessibility fallback: %{public}@ manual=%d enhanced=%d",
        app_id, (int)manual, (int)enhanced);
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

static NSString *clipboard_edit(pid_t pid, id focus, NSString *translation, bool select_all, uint64_t generation) {
    if (!CGPreflightPostEventAccess()) return nil;
    NSPasteboard *board = NSPasteboard.generalPasteboard;
    NSInteger original = board.changeCount;
    NSArray *saved = snapshot(board);
    if (!saved || original != board.changeCount) return nil;
    if (select_all) {
        if (!selection_is_current(pid, focus, generation) || !post_command(pid, kVK_ANSI_A)) return nil;
        [NSThread sleepForTimeInterval:0.055];
    }
    if (!selection_is_current(pid, focus, generation) || board.changeCount != original) return nil;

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
        if (written && selection_is_current(pid, focus, generation) && post_command(pid, kVK_ANSI_V)) {
            // Let the target dispatch the paste command before restoring the data.
            [NSThread sleepForTimeInterval:0.30];
            result = translation;
        }
    } else if (post_command(pid, kVK_ANSI_C)) {
        for (unsigned attempt = 0; attempt < 35; ++attempt) {
            if (attempt) [NSThread sleepForTimeInterval:0.012];
            if (!selection_is_current(pid, focus, generation)) break;
            NSInteger current = board.changeCount;
            if (current == original) continue;
            NSString *copied = [board stringForType:NSPasteboardTypeString];
            if (board.changeCount == current) {
                restore_if_count = current;
                if (selection_is_current(pid, focus, generation)) result = copied;
            }
            break;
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

bool echo_system_dark(void) {
    @autoreleasepool {
        return [[NSUserDefaults.standardUserDefaults stringForKey:@"AppleInterfaceStyle"]
            isEqualToString:@"Dark"];
    }
}

static uint64_t focus_id(pid_t pid, id focus) {
    return focus ? ((uint64_t)(uint32_t)pid << 32) | (uint32_t)[focus hash] : 0;
}

bool echo_read_input(EchoInput *out, bool copy) {
    @autoreleasepool {
        if (!AXIsProcessTrusted()) return false;
        NSRunningApplication *app = NSWorkspace.sharedWorkspace.frontmostApplication;
        pid_t pid = app.processIdentifier;
        if (pid <= 0) return false;
        id focus = focused_element(pid);
        if (copy && !focus) return false;
        NSArray *chain = ancestors(focus);
        out->secure = secure_chain(chain);
        id editor = out->secure ? nil : editable_node(chain);
        out->focus_id = focus_id(pid, focus);
        NSString *app_id = app.bundleIdentifier ?: app.localizedName ?: @"";
        if (pid == getpid()) app_id = NSBundle.mainBundle.bundleIdentifier ?: @"echotype";
        AXUIElementRef anchor = ax_element(editor ?: focus);
        out->rect = bounds(anchor);
        if (out->rect.width == 0) {
            AXUIElementRef ax_app = AXUIElementCreateApplication(pid);
            AXUIElementSetMessagingTimeout(ax_app, 0.15f);
            id window = attribute(ax_app, kAXFocusedWindowAttribute);
            out->rect = bounds(ax_element(window));
            CFRelease(ax_app);
        }
        NSString *text = nil;
        NSString *placeholder = nil;
        if (!out->secure && !IsSecureEventInputEnabled()) {
            if (copy) {
                if (can_use_clipboard(focus, editor)) {
                    uint64_t generation = atomic_load_explicit(&input_generation, memory_order_relaxed);
                    text = clipboard_edit(pid, focus, nil, true, generation);
                }
                if (!text.length) return false;
            } else {
                text = editor_text(ax_element(editor));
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
        NSPoint mouse = NSEvent.mouseLocation;
        uint64_t generation = atomic_load_explicit(&input_generation, memory_order_relaxed);
        NSRunningApplication *app = NSWorkspace.sharedWorkspace.frontmostApplication;
        pid_t pid = app.processIdentifier;
        if (pid <= 0) return false;
        id focus = focused_element(pid);
        NSArray *chain = ancestors(focus);
        if (secure_chain(chain)) return false;

        NSString *app_id = app.bundleIdentifier ?: app.localizedName ?: @"";
        NSString *text = nil;
        id selection_node = nil;
        for (id node in chain) {
            NSString *selected = string_attribute(ax_element(node), kAXSelectedTextAttribute);
            if (selected.length) {
                text = selected;
                selection_node = node;
                break;
            }
        }
        if (!text.length) {
            text = clipboard_edit(pid, focus, nil, false, generation);
        }
        NSString *cleaned = clean_text(text);
        if (![cleaned stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].length) {
            return false;
        }

        EchoRect anchor = selection_node ? selection_bounds(ax_element(selection_node)) : (EchoRect){0};
        for (id node in chain) {
            if (anchor.width > 0) break;
            if (node != selection_node) anchor = selection_bounds(ax_element(node));
        }
        if (!selection_is_current(pid, focus, generation)) return false;

        CGFloat top = NSMaxY(NSScreen.screens.firstObject.frame);
        out->rect = anchor.width > 0 ? anchor : (EchoRect){lround(mouse.x), lround(top - mouse.y), 1, 1};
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

int32_t echo_has_selection(void) {
    @autoreleasepool {
        if (!AXIsProcessTrusted() || IsSecureEventInputEnabled()) return -1;
        NSRunningApplication *app = NSWorkspace.sharedWorkspace.frontmostApplication;
        pid_t pid = app.processIdentifier;
        if (pid <= 0) return -1;
        id focus = focused_element(pid);
        NSArray *chain = ancestors(focus);
        if (secure_chain(chain)) return -1;
        bool saw_empty = false;
        for (id node in chain) {
            AXUIElementRef el = ax_element(node);
            if (!el) continue;
            id rawSelected = attribute(el, kAXSelectedTextAttribute);
            if ([rawSelected isKindOfClass:NSAttributedString.class]) {
                rawSelected = [rawSelected string];
            }
            if ([rawSelected isKindOfClass:NSString.class]) {
                NSString *cleaned = clean_text(rawSelected);
                if ([[cleaned stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet] length] > 0) {
                    return 1;
                }
                saw_empty = true;
            }
            CFRange range;
            if (ax_value(attribute(el, kAXSelectedTextRangeAttribute), kAXValueCFRangeType, &range)) {
                if (range.length > 0) {
                    return 1;
                }
                saw_empty = true;
            }
        }
        return saw_empty ? 0 : -1;
    }
}

void echo_free_input(EchoInput *input) {
    free(input->app_id);
    free(input->text);
    free(input->placeholder);
}

bool echo_replace_input(const uint8_t *text, size_t length,
                        const uint8_t *expected, size_t expected_length, const char *expected_app,
                        uint64_t expected_focus) {
    @autoreleasepool {
        uint64_t generation = atomic_load_explicit(&input_generation, memory_order_relaxed);
        if (!AXIsProcessTrusted() || IsSecureEventInputEnabled()) return false;
        NSRunningApplication *app = NSWorkspace.sharedWorkspace.frontmostApplication;
        pid_t pid = app.processIdentifier;
        if (pid <= 0) return false;
        NSString *appID = app.bundleIdentifier ?: app.localizedName;
        if (pid == getpid()) appID = NSBundle.mainBundle.bundleIdentifier ?: @"echotype";
        if (![appID isEqualToString:[NSString stringWithUTF8String:expected_app]]) return false;
        id focus = focused_element(pid);
        if (!expected_focus || expected_focus != focus_id(pid, focus)) return false;
        NSArray *chain = ancestors(focus);
        if (secure_chain(chain)) return false;
        id editor = editable_node(chain);
        AXUIElementRef element = ax_element(editor);
        NSString *translation = [[NSString alloc] initWithBytes:text length:length
            encoding:NSUTF8StringEncoding];
        if (!translation || !still_focused(pid, focus)) return false;
        NSString *value = editor_text(element);
        NSString *original = [[NSString alloc] initWithBytes:expected
            length:expected_length encoding:NSUTF8StringEncoding];
        if (!original.length || (value && ![clean_text(value) isEqualToString:original])) return false;
        if (element && value && settable(element, kAXValueAttribute)
            && selection_is_current(pid, focus, generation) && AXUIElementSetAttributeValue(element, kAXValueAttribute,
                (__bridge CFStringRef)translation) == kAXErrorSuccess) {
            return true;
        }
        if (!can_use_clipboard(focus, editor)) return false;
        if (!value) {
            // The manual capture already selected the source. Do not select
            // newly typed text while checking that the selection still matches.
            NSString *copied = clipboard_edit(pid, focus, nil, false, generation);
            if (![clean_text(copied) isEqualToString:original]) return false;
        }
        return clipboard_edit(pid, focus, translation, value != nil, generation) != nil;
    }
}

@interface EchoWatcher : NSObject
@property(nonatomic) EchoSignalCallback signal;
@property(nonatomic) EchoCtrlCallback control;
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
@property(nonatomic, copy) NSString *app_id;
@property(nonatomic) bool tried_editor_accessibility;
@property(nonatomic) NSTimeInterval editor_retry_until;
@property(nonatomic) NSUInteger ime_generation;
- (void)refreshApplication;
- (void)refreshFocus;
- (void)textChanged:(enum EchoSignal)signal;
- (void)keyboard:(CGKeyCode)key flags:(CGEventFlags)flags;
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

static uint8_t modifier_mask(CGEventFlags flags, CGEventFlags modifier, CGEventFlags left, CGEventFlags right) {
    if (!(flags & modifier)) return 0;
    uint8_t sides = ((flags & left) ? 1 : 0) | ((flags & right) ? 2 : 0);
    return sides ?: 1;
}

static CGEventRef key_event(CGEventTapProxy proxy, CGEventType type, CGEventRef event, void *data) {
    (void)proxy;
    EchoWatcher *watch = (__bridge EchoWatcher *)data;
    if (type == kCGEventTapDisabledByTimeout || type == kCGEventTapDisabledByUserInput) {
        watch.control(0, 0, true, 0);
        watch.control(1, 0, true, 0);
        watch.control(2, 0, true, 0);
        memset(held_keys, 0, sizeof(held_keys));
        atomic_fetch_add_explicit(&input_generation, 1, memory_order_relaxed);
        if (watch.tap) CGEventTapEnable(watch.tap, true);
        return event;
    }
    if (CGEventGetIntegerValueField(event, kCGEventSourceUserData) == SyntheticEvent) return event;

    bool key_event = type == kCGEventKeyDown || type == kCGEventKeyUp;
    bool mouse_press = type == kCGEventLeftMouseDown || type == kCGEventRightMouseDown || type == kCGEventOtherMouseDown;
    CGKeyCode key = key_event || type == kCGEventFlagsChanged
        ? (CGKeyCode)CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode) : 0;
    CGEventFlags flags = CGEventGetFlags(event);
    uint8_t control = modifier_mask(flags, kCGEventFlagMaskControl, NX_DEVICELCTLKEYMASK, NX_DEVICERCTLKEYMASK);
    uint8_t alt = modifier_mask(flags, kCGEventFlagMaskAlternate, NX_DEVICELALTKEYMASK, NX_DEVICERALTKEYMASK);
    uint8_t command = modifier_mask(flags, kCGEventFlagMaskCommand, NX_DEVICELCMDKEYMASK, NX_DEVICERCMDKEYMASK);
    bool ctrl_event = type == kCGEventFlagsChanged && (key == kVK_Control || key == kVK_RightControl);
    bool alt_event = type == kCGEventFlagsChanged && (key == kVK_Option || key == kVK_RightOption);
    bool cmd_event = type == kCGEventFlagsChanged && (key == kVK_Command || key == kVK_RightCommand);
    bool secure = IsSecureEventInputEnabled();
    if (key_event && key < sizeof(held_keys) / sizeof(held_keys[0])) {
        held_keys[key] = type == kCGEventKeyDown;
    }
    bool blocked = secure || !watch.trusted || (flags & (kCGEventFlagMaskShift | kCGEventFlagMaskSecondaryFn));
    bool ctrl_other = blocked || !ctrl_event || command || alt;
    bool alt_other = blocked || !alt_event || command || control;
    bool cmd_other = blocked || !cmd_event || control || alt;
    if ((control && !ctrl_other) || (alt && !alt_other) || (command && !cmd_other)) {
        bool any_pressed = false;
        for (size_t i = 0; i < sizeof(held_keys) / sizeof(held_keys[0]) && !any_pressed; ++i) {
            any_pressed = held_keys[i];
        }
        for (CGMouseButton button = 0; button < 5 && !any_pressed; ++button) {
            any_pressed = CGEventSourceButtonState(kCGEventSourceStateCombinedSessionState, button);
        }
        if (any_pressed) {
            ctrl_other = true;
            alt_other = true;
            cmd_other = true;
        }
    }
    if (type == kCGEventKeyDown || mouse_press || type == kCGEventScrollWheel
        || (ctrl_event && control) || (alt_event && alt) || (cmd_event && command)) {
        atomic_fetch_add_explicit(&input_generation, 1, memory_order_relaxed);
    }
    uint64_t ts_ms = CGEventGetTimestamp(event) / NSEC_PER_MSEC;
    watch.control(0, control, ctrl_other, ts_ms);
    watch.control(1, alt, alt_other, ts_ms);
    watch.control(2, command, cmd_other, ts_ms);

    if (mouse_press) {
        CGPoint loc = CGEventGetLocation(event);
        if (echo_overlay_is_visible_and_outside(loc.x, loc.y) && watch.signal) {
            watch.signal(EchoOutsideClick);
        }
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 60 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
            [watch refreshFocus];
        });
    } else if (type == kCGEventKeyDown && !secure) {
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
    NSRunningApplication *front = NSWorkspace.sharedWorkspace.frontmostApplication;
    pid_t pid = front.processIdentifier;
    if (_pid == pid && _trusted == trusted) {
        // A renderer can expose its editor asynchronously without issuing a focus notification.
        if (trusted && _editor_retry_until > NSProcessInfo.processInfo.systemUptime) {
            [self refreshFocus];
        }
        return;
    }
    _control(0, 0, true, 0);
    _control(1, 0, true, 0);
    _control(2, 0, true, 0);
    atomic_fetch_add_explicit(&input_generation, 1, memory_order_relaxed);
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
    _app_id = front.bundleIdentifier ?: @"";
    _tried_editor_accessibility = false;
    _editor_retry_until = 0;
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
    if (!_trusted || !_application || _pid == getpid()) return;
    id focus = focused_element(_pid);
    bool same_focus = (!focus && !_focus) || [focus isEqual:_focus];
    NSTimeInterval now = NSProcessInfo.processInfo.systemUptime;
    bool retrying = _editor_retry_until > now;
    if (same_focus && _focus && !retrying) return;

    NSArray *chain = ancestors(focus);
    bool secure = secure_chain(chain);
    id editor = secure ? nil : editable_node(chain);
    bool may_need_accessibility = !secure && (editor ? !editor_text(ax_element(editor)) : may_hide_editor(focus));
    if (!_tried_editor_accessibility && may_need_accessibility) {
        _tried_editor_accessibility = true;
        _editor_retry_until = now + 4;
        request_editor_accessibility(_application, _app_id);
    } else if (!may_need_accessibility) {
        _editor_retry_until = 0;
    }

    bool same_editor = (!editor && !_editor) || [editor isEqual:_editor];
    if (same_focus && same_editor && secure == _secure) {
        if (retrying && editor && !may_need_accessibility) _signal(EchoValue);
        return;
    }

    [self endComposition];
    [self observeEditor:ax_element(_editor) enable:false];
    _focus = focus;
    _secure = secure;
    _marked_supported = false;
    _editor = editor;
    if (_tried_editor_accessibility && editor && !may_need_accessibility) {
        os_log_debug(OS_LOG_DEFAULT, "EchoType accessibility fallback found an editor: %{public}@", _app_id);
    }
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

- (void)keyboard:(CGKeyCode)key flags:(CGEventFlags)flags {
    if (!_trusted || _secure || IsSecureEventInputEnabled()) return;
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
    if (!_trusted) return;
    if (!_tap) {
        CGEventMask mask = CGEventMaskBit(kCGEventKeyDown) | CGEventMaskBit(kCGEventKeyUp)
            | CGEventMaskBit(kCGEventFlagsChanged)
            | CGEventMaskBit(kCGEventLeftMouseDown) | CGEventMaskBit(kCGEventLeftMouseUp)
            | CGEventMaskBit(kCGEventRightMouseDown) | CGEventMaskBit(kCGEventRightMouseUp)
            | CGEventMaskBit(kCGEventOtherMouseDown) | CGEventMaskBit(kCGEventOtherMouseUp)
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

void echo_watch(EchoSignalCallback callback, EchoCtrlCallback control) {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (watcher) return;
        watcher = [EchoWatcher new];
        watcher.signal = callback;
        watcher.control = control;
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
