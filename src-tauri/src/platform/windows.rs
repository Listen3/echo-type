use anyhow::{anyhow, Context, Result};
use arboard::Clipboard;
use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::mem::size_of;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc as std_mpsc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::Sender;
use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut};
use windows::core::PWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::DataExchange::{GetClipboardOwner, GetClipboardSequenceNumber};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern,
    IUIAutomationValuePattern, SetWinEventHook, UIA_ComboBoxControlTypeId,
    UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_TextPatternId, UIA_ValuePatternId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DELETE, VK_ESCAPE, VK_LCONTROL,
    VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RETURN, VK_RMENU, VK_RSHIFT, VK_RWIN,
    VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo,
    GetMessageW, GetWindowRect, GetWindowThreadProcessId, SetWindowsHookExW, TranslateMessage,
    EVENT_OBJECT_FOCUS, EVENT_OBJECT_IME_CHANGE, EVENT_OBJECT_IME_HIDE, EVENT_OBJECT_IME_SHOW,
    EVENT_OBJECT_TEXTSELECTIONCHANGED, EVENT_OBJECT_VALUECHANGE, EVENT_SYSTEM_FOREGROUND,
    GUITHREADINFO, HHOOK, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL, WH_MOUSE_LL,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MBUTTONDOWN,
    WM_MOUSEHWHEEL, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_SYSKEYDOWN, WM_XBUTTONDOWN,
};

use super::ctrl_tap::{CtrlTap, TapKind};
use crate::platform::windows_overlay::NativeOverlayHost;
use crate::platform::{
    FocusedInputContext, InputSignal, OverlayAction, OverlayPlacement, OverlayRenderState,
    PermissionStatus, PlatformBridge, ReadCapability, ScreenRect,
};

const LLKHF_INJECTED_FLAG: u32 = 0x10;
const OVERLAY_GAP_PX: i32 = 8;
const IA2_EVENT_TEXT_INSERTED: u32 = 0x010B;
const IA2_EVENT_TEXT_REMOVED: u32 = 0x010C;
const IA2_EVENT_TEXT_UPDATED: u32 = 0x010D;

static SIGNAL_TX: OnceLock<Sender<InputSignal>> = OnceLock::new();
static CTRL_EPOCH: OnceLock<Instant> = OnceLock::new();
static INPUT_GENERATION: AtomicU64 = AtomicU64::new(0);
static FOCUS_GENERATION: AtomicU64 = AtomicU64::new(0);
static ACCEPT_ENTER_MODS: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static CTRL_TAP: RefCell<CtrlTap> = RefCell::default();
    static ALT_TAP: RefCell<CtrlTap> = RefCell::default();
    static HELD_KEYS: RefCell<[bool; 256]> = const { RefCell::new([false; 256]) };
}

fn update_ctrl_tap(control: u8, other_input: bool) {
    let signal = CTRL_TAP.with(|tap| {
        tap.borrow_mut()
            .update_for(TapKind::Ctrl, control, other_input, monotonic_ms())
    });
    if let (Some(tx), Some(signal)) = (SIGNAL_TX.get(), signal) {
        let _ = tx.try_send(signal);
    }
}

fn update_alt_tap(alt: u8, other_input: bool) {
    let signal = ALT_TAP.with(|tap| {
        tap.borrow_mut()
            .update_for(TapKind::Alt, alt, other_input, monotonic_ms())
    });
    if let (Some(tx), Some(signal)) = (SIGNAL_TX.get(), signal) {
        let _ = tx.try_send(signal);
    }
}

pub(crate) fn monotonic_ms() -> u64 {
    CTRL_EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}

enum UiaQueryKind {
    Focused,
    Selection,
}

type UiaRequest = (UiaQueryKind, std_mpsc::Sender<Result<Option<FocusedInputContext>>>);

pub struct WindowsBridge {
    uia_tx: std_mpsc::SyncSender<UiaRequest>,
    uia_lock: Mutex<()>,
    clipboard_lock: Mutex<()>,
    overlay_host: NativeOverlayHost,
}

impl WindowsBridge {
    pub fn new() -> Self {
        let (uia_tx, uia_rx) = std_mpsc::sync_channel::<UiaRequest>(4);

        thread::Builder::new()
            .name("echotype-uia-sta".to_string())
            .spawn(move || unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                let automation: Result<IUIAutomation> =
                    CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
                        .map_err(|e| anyhow!("Failed to create IUIAutomation: {}", e));

                while let Ok((kind, reply_tx)) = uia_rx.recv() {
                    let res = match (&automation, kind) {
                        (Ok(uia), UiaQueryKind::Focused) => query_focused_uia(uia),
                        (Ok(uia), UiaQueryKind::Selection) => query_selection_uia(uia),
                        (Err(e), _) => Err(anyhow!("{}", e)),
                    };
                    let _ = reply_tx.send(res);
                }
                CoUninitialize();
            })
            .expect("failed to spawn UIA STA thread");

        Self {
            uia_tx,
            uia_lock: Mutex::new(()),
            clipboard_lock: Mutex::new(()),
            overlay_host: NativeOverlayHost::new(),
        }
    }

    fn read_clipboard_input(&self, select_all: bool) -> Result<Option<FocusedInputContext>> {
        let _guard = self
            .clipboard_lock
            .lock()
            .map_err(|_| anyhow!("Clipboard lock poisoned"))?;

        let target = focus_id(true);
        let generation = INPUT_GENERATION.load(Ordering::Relaxed);
        let current = || target != 0 && focus_id(true) == target
            && generation == INPUT_GENERATION.load(Ordering::Relaxed);
        let (fg_pid, app_id) = unsafe { foreground_process_info() };
        let focused = self.get_focused_context()
            .map_err(|_| anyhow!("无法确认输入框，请选中文字后使用划词翻译"))?;
        if focused.as_ref().is_some_and(|c| c.is_password) {
            return Ok(None);
        }
        let fallback_rect = focused
            .and_then(|c| c.input_rect)
            .or_else(|| unsafe { foreground_window_rect() });

        let mut clipboard = Clipboard::new().context("Failed to open clipboard")?;
        let previous_text = clipboard.get_text().ok();
        let before = unsafe { GetClipboardSequenceNumber() };
        thread::sleep(Duration::from_millis(30));
        if !current() || unsafe { GetClipboardSequenceNumber() != before
            || !release_modifiers_and_send_combo(VIRTUAL_KEY(0x43), select_all) } {
            return Ok(None);
        }
        let Some(text) = Self::read_copy(&mut clipboard, previous_text, before, fg_pid, current) else {
            return Ok(None);
        };
        if text.trim().is_empty() {
            return Ok(None);
        }

        Ok(Some(FocusedInputContext {
            app_id,
            focus_id: target,
            text,
            placeholder_hint: None,
            input_rect: fallback_rect,
            is_password: false,
            is_editable: true,
            capability: ReadCapability::FullText,
        }))
    }

    fn read_copy(
        clipboard: &mut Clipboard,
        previous: Option<String>,
        before: u32,
        pid: u32,
        current: impl Fn() -> bool,
    ) -> Option<String> {
        for _ in 0..19 {
            if !current() {
                return None;
            }
            let copied = unsafe { GetClipboardSequenceNumber() };
            if copied == before {
                thread::sleep(Duration::from_millis(12));
                continue;
            }
            if !unsafe { clipboard_belongs_to(pid) } {
                return None;
            }
            let text = clipboard.get_text().ok();
            if unsafe { GetClipboardSequenceNumber() } != copied {
                return None;
            }
            // Cancellation invalidates the result, but our copy still needs cleanup.
            if let Some(prev) = previous {
                let _ = clipboard.set_text(prev);
            }
            return if current() { text } else { None };
        }
        None
    }
}

unsafe fn inspect_uia_element(
    elem: &IUIAutomationElement,
    app_id: String,
) -> (FocusedInputContext, bool) {
    let is_password = elem
        .CurrentIsPassword()
        .map(|b| b.as_bool())
        .unwrap_or(false);
    let is_enabled = elem
        .CurrentIsEnabled()
        .map(|b| b.as_bool())
        .unwrap_or(true);
    let rect = elem
        .CurrentBoundingRectangle()
        .ok()
        .filter(|r| r.right > r.left && r.bottom > r.top)
        .map(|r| ScreenRect {
            x: r.left,
            y: r.top,
            width: r.right - r.left,
            height: r.bottom - r.top,
        });

    if is_password || !is_enabled {
        return (
            FocusedInputContext {
                app_id,
                focus_id: 0,
                text: String::new(),
                placeholder_hint: None,
                input_rect: rect,
                is_password,
                is_editable: false,
                capability: ReadCapability::Unsupported,
            },
            !is_enabled,
        );
    }

    let help_text = elem
        .CurrentHelpText()
        .ok()
        .map(|b| b.to_string())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let elem_name = elem
        .CurrentName()
        .ok()
        .map(|b| b.to_string())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let aria_placeholder = elem
        .CurrentAriaProperties()
        .ok()
        .and_then(|b| parse_aria_placeholder(&b.to_string()));

    let ctrl_type = elem.CurrentControlType().ok();
    let mut is_editable = matches!(
        ctrl_type,
        Some(t) if t == UIA_EditControlTypeId || t == UIA_ComboBoxControlTypeId
    );

    let mut value_text: Option<String> = None;
    let mut explicitly_readonly = false;

    if let Ok(val_pat) = elem.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
    {
        let readonly = val_pat
            .CurrentIsReadOnly()
            .map(|b| b.as_bool())
            .unwrap_or(false);
        if readonly {
            explicitly_readonly = true;
            is_editable = false;
        } else {
            is_editable = true;
            if let Ok(bstr) = val_pat.CurrentValue() {
                value_text = Some(sanitize_uia_text(&bstr.to_string()));
            }
        }
    }

    let mut text_pat_text: Option<String> = None;
    if !explicitly_readonly {
        let is_doc_candidate = matches!(
            ctrl_type,
            Some(t)
                if t == UIA_EditControlTypeId
                    || t == UIA_DocumentControlTypeId
                    || t == UIA_ComboBoxControlTypeId
        );
        if is_doc_candidate {
            if let Ok(text_pat) =
                elem.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            {
                if let Ok(range) = text_pat.DocumentRange() {
                    if let Ok(bstr) = range.GetText(12000) {
                        let txt = sanitize_uia_text(&bstr.to_string());
                        if ctrl_type == Some(UIA_DocumentControlTypeId) {
                            // Heuristic: treat Document controls up to 12000 chars (e.g. Notepad / rich input)
                            // as editable when not marked readonly; avoid large web page articles.
                            if txt.chars().count() <= 12000 {
                                is_editable = true;
                                text_pat_text = Some(txt);
                            }
                        } else {
                            is_editable = true;
                            text_pat_text = Some(txt);
                        }
                    }
                }
            }
        }
    }

    let prefer_text_pattern = matches!(
        ctrl_type,
        Some(t) if t == UIA_EditControlTypeId || t == UIA_DocumentControlTypeId
    );
    let (extracted_text, matched_hint) = resolve_extracted_text_and_hint(
        prefer_text_pattern,
        explicitly_readonly,
        value_text,
        text_pat_text,
        help_text.as_deref(),
        elem_name.as_deref(),
        aria_placeholder.as_deref(),
    );

    let (text, capability) = match extracted_text {
        Some(t) if is_editable => (t, ReadCapability::FullText),
        _ => (String::new(), ReadCapability::Unsupported),
    };

    (
        FocusedInputContext {
            app_id,
            focus_id: 0,
            text,
            placeholder_hint: matched_hint,
            input_rect: rect,
            is_password: false,
            is_editable,
            capability,
        },
        explicitly_readonly,
    )
}

unsafe fn query_focused_uia(uia: &IUIAutomation) -> Result<Option<FocusedInputContext>> {
    let elem: IUIAutomationElement = match uia.GetFocusedElement() {
        Ok(el) => el,
        Err(_) => return Ok(None),
    };

    let pid = elem.CurrentProcessId().unwrap_or(0) as u32;
    let elem_app = if pid != 0 {
        process_name_from_pid(pid)
    } else {
        None
    };
    let (fg_pid, fg_name) = foreground_process_info();
    let app_id = resolve_host_app_id(elem_app, fg_pid, std::process::id(), &fg_name);

    let (ctx, explicitly_readonly) = inspect_uia_element(&elem, app_id.clone());

    if ctx.capability == ReadCapability::Unsupported && !ctx.is_password && !explicitly_readonly {
        if let Ok(walker) = uia.ControlViewWalker() {
            let mut curr = elem;
            for _ in 0..4 {
                let Ok(parent) = walker.GetParentElement(&curr) else {
                    break;
                };
                let (parent_ctx, parent_ro) = inspect_uia_element(&parent, app_id.clone());
                if parent_ctx.is_password || parent_ro {
                    return Ok(Some(ctx));
                }
                if parent_ctx.is_editable && parent_ctx.capability == ReadCapability::FullText {
                    return Ok(Some(parent_ctx));
                }
                curr = parent;
            }
        }
    }

    Ok(Some(ctx))
}

unsafe fn query_selection_uia(uia: &IUIAutomation) -> Result<Option<FocusedInputContext>> {
    let elem: IUIAutomationElement = match uia.GetFocusedElement() {
        Ok(el) => el,
        Err(_) => return Ok(None),
    };

    let pid = elem.CurrentProcessId().unwrap_or(0) as u32;
    let elem_app = if pid != 0 {
        process_name_from_pid(pid)
    } else {
        None
    };
    let (fg_pid, fg_name) = foreground_process_info();
    let app_id = resolve_host_app_id(elem_app, fg_pid, std::process::id(), &fg_name);

    let is_password = elem
        .CurrentIsPassword()
        .map(|b| b.as_bool())
        .unwrap_or(false);
    if is_password {
        return Ok(Some(FocusedInputContext {
            app_id,
            focus_id: 0,
            text: String::new(),
            placeholder_hint: None,
            input_rect: None,
            is_password: true,
            is_editable: false,
            capability: ReadCapability::Unsupported,
        }));
    }

    let cursor_rect = cursor_anchor_rect();
    let elem_rect = elem
        .CurrentBoundingRectangle()
        .ok()
        .filter(|r| r.right > r.left && r.bottom > r.top && (r.bottom - r.top) <= 140)
        .map(|r| ScreenRect {
            x: r.left,
            y: r.top,
            width: r.right - r.left,
            height: r.bottom - r.top,
        });

    if let Ok(text_pat) = elem.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) {
        if let Ok(sel_arr) = text_pat.GetSelection() {
            let count = sel_arr.Length().unwrap_or(0);
            let mut collected = String::new();
            for i in 0..count.min(8) {
                if let Ok(range) = sel_arr.GetElement(i) {
                    if let Ok(bstr) = range.GetText(12000) {
                        let part = sanitize_uia_text(&bstr.to_string());
                        if !part.is_empty() {
                            if !collected.is_empty() {
                                collected.push('\n');
                            }
                            collected.push_str(&part);
                        }
                    }
                }
            }
            if !collected.trim().is_empty() {
                return Ok(Some(FocusedInputContext {
                    app_id,
                    focus_id: 0,
                    text: collected,
                    placeholder_hint: None,
                    input_rect: cursor_rect.or(elem_rect),
                    is_password: false,
                    is_editable: false,
                    capability: ReadCapability::FullText,
                }));
            }
            return Ok(Some(FocusedInputContext {
                app_id,
                focus_id: 0,
                text: String::new(),
                placeholder_hint: None,
                input_rect: None,
                is_password: false,
                is_editable: false,
                capability: ReadCapability::FullText,
            }));
        }
    }

    Ok(None)
}

unsafe fn cursor_anchor_rect() -> Option<ScreenRect> {
    let mut pt = POINT::default();
    if GetCursorPos(&mut pt).is_ok() {
        Some(ScreenRect {
            x: pt.x - 160,
            y: pt.y - 22,
            width: 320,
            height: 30,
        })
    } else {
        foreground_window_rect()
    }
}

unsafe fn process_name_from_pid(pid: u32) -> Option<String> {
    let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(
        handle,
        PROCESS_NAME_WIN32,
        PWSTR(buf.as_mut_ptr()),
        &mut len,
    )
    .is_ok();
    let _ = windows::Win32::Foundation::CloseHandle(handle);
    if !ok || len == 0 {
        return None;
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    full.rsplit('\\').next().map(|s| s.to_ascii_lowercase())
}

fn resolve_host_app_id(
    elem_app: Option<String>,
    fg_pid: u32,
    self_pid: u32,
    fg_app: &str,
) -> String {
    if fg_pid != 0 && fg_pid == self_pid {
        return if fg_app.is_empty() {
            "echotype.exe".to_string()
        } else {
            fg_app.to_string()
        };
    }
    if let Some(ref name) = elem_app {
        if !name.is_empty() && !name.eq_ignore_ascii_case("msedgewebview2.exe") {
            return name.clone();
        }
    }
    if !fg_app.is_empty() {
        fg_app.to_string()
    } else {
        elem_app.unwrap_or_default()
    }
}

unsafe fn foreground_process_info() -> (u32, String) {
    let hwnd = GetForegroundWindow();
    if hwnd.0.is_null() {
        return (0, String::new());
    }
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 {
        return (0, String::new());
    }
    (pid, process_name_from_pid(pid).unwrap_or_default())
}

pub(crate) unsafe fn foreground_window_rect() -> Option<ScreenRect> {
    let hwnd = GetForegroundWindow();
    if hwnd.0.is_null() {
        return None;
    }
    let mut rect = RECT::default();
    if GetWindowRect(hwnd, &mut rect).is_ok() && rect.right > rect.left && rect.bottom > rect.top {
        Some(ScreenRect {
            x: rect.left,
            y: rect.top,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
        })
    } else {
        None
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: windows::Win32::UI::Accessibility::HWINEVENTHOOK,
    event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    if let Some(tx) = SIGNAL_TX.get() {
        if matches!(event, EVENT_SYSTEM_FOREGROUND | EVENT_OBJECT_FOCUS)
            && super::windows_overlay::is_overlay_menu_suppressing_focus()
        {
            return;
        }
        if matches!(event, EVENT_SYSTEM_FOREGROUND | EVENT_OBJECT_FOCUS) {
            FOCUS_GENERATION.fetch_add(1, Ordering::Relaxed);
        }
        if event == EVENT_SYSTEM_FOREGROUND {
            INPUT_GENERATION.fetch_add(1, Ordering::Relaxed);
        }
        let sig = match event {
            EVENT_OBJECT_VALUECHANGE
            | IA2_EVENT_TEXT_INSERTED
            | IA2_EVENT_TEXT_REMOVED
            | IA2_EVENT_TEXT_UPDATED => InputSignal::ValueChanged,
            EVENT_OBJECT_TEXTSELECTIONCHANGED => InputSignal::TextSelectionChanged,
            EVENT_OBJECT_IME_SHOW => InputSignal::ImeComposing,
            EVENT_OBJECT_IME_CHANGE => InputSignal::ImeChanged,
            EVENT_OBJECT_IME_HIDE => InputSignal::ImeEnded,
            EVENT_OBJECT_FOCUS => InputSignal::FocusChanged,
            EVENT_SYSTEM_FOREGROUND => InputSignal::ForegroundChanged,
            _ => return,
        };
        let _ = tx.try_send(sig);
    }
}

unsafe fn key_is_down(key: VIRTUAL_KEY) -> bool {
    GetAsyncKeyState(key.0 as i32) < 0
}

// Another application can consume a key-up. Don't let an old key-down
// suppress all future Ctrl/Alt taps until that same key is used again.
fn other_keys_held() -> bool {
    HELD_KEYS.with(|keys| {
        keys.borrow_mut().iter_mut().enumerate().any(|(vk, held)| {
            if *held {
                *held = unsafe { key_is_down(VIRTUAL_KEY(vk as u16)) };
            }
            *held
        })
    })
}

unsafe fn other_modifiers_down() -> bool {
    [VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN].into_iter().any(|key| key_is_down(key))
}

unsafe fn other_modifiers_down_for_alt() -> bool {
    [VK_CONTROL, VK_SHIFT, VK_LWIN, VK_RWIN]
        .into_iter()
        .any(|key| key_is_down(key))
}

fn accept_enter_mask(key: &str) -> u32 {
    key.parse::<Shortcut>().ok()
        .filter(|s| s.key == Code::Enter)
        .map_or(0, |s| s.mods.bits())
}

pub(crate) fn set_accept_shortcut(key: &str) {
    ACCEPT_ENTER_MODS.store(accept_enter_mask(key), Ordering::Relaxed);
}

unsafe fn accept_enter_pressed() -> bool {
    let registered = ACCEPT_ENTER_MODS.load(Ordering::Relaxed);
    if registered == 0 {
        return false;
    }
    let mut held = Modifiers::empty();
    held.set(Modifiers::CONTROL, key_is_down(VK_CONTROL));
    held.set(Modifiers::ALT, key_is_down(VK_MENU));
    held.set(Modifiers::SHIFT, key_is_down(VK_SHIFT));
    held.set(Modifiers::SUPER, key_is_down(VK_LWIN) || key_is_down(VK_RWIN));
    held.bits() == registered
}

unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let msg = wparam.0 as u32;
        let kbd = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
        if kbd.flags.0 & LLKHF_INJECTED_FLAG == 0 {
            let vk = VIRTUAL_KEY(kbd.vkCode as u16);
            let ctrl_key = match vk {
                VK_CONTROL | VK_LCONTROL => 1,
                VK_RCONTROL => 2,
                _ => 0,
            };
            let alt_key = match vk {
                VK_MENU | VK_LMENU => 1,
                VK_RMENU => 2,
                _ => 0,
            };
            let ctrl_held = CTRL_TAP.with(|tap| tap.borrow().held());
            let alt_held = ALT_TAP.with(|tap| tap.borrow().held());
            if down {
                INPUT_GENERATION.fetch_add(1, Ordering::Relaxed);
            }
            if ctrl_key != 0 {
                let next = if down { ctrl_held | ctrl_key } else { ctrl_held & !ctrl_key };
                update_ctrl_tap(next, other_keys_held() || other_modifiers_down());
                update_alt_tap(alt_held, true);
            } else if alt_key != 0 {
                let next = if down { alt_held | alt_key } else { alt_held & !alt_key };
                update_alt_tap(next, other_keys_held() || other_modifiers_down_for_alt());
                update_ctrl_tap(ctrl_held, true);
            } else {
                HELD_KEYS.with(|keys| {
                    if let Some(key) = keys.borrow_mut().get_mut(kbd.vkCode as usize) {
                        *key = down;
                    }
                });
                update_ctrl_tap(ctrl_held, true);
                update_alt_tap(alt_held, true);
                if down {
                    if let Some(tx) = SIGNAL_TX.get() {
                        let signal = match vk {
                            VK_ESCAPE => Some(InputSignal::EscapePressed),
                            // Tauri handles the registered combination. Treating it
                            // as plain Enter would also start the send/dismiss timer.
                            VK_RETURN if accept_enter_pressed() => None,
                            VK_RETURN => Some(InputSignal::EnterPressed),
                            VK_BACK | VK_DELETE => Some(InputSignal::DeleteActivity),
                            VIRTUAL_KEY(0x58) | VIRTUAL_KEY(0x5A) if ctrl_held != 0 => {
                                Some(InputSignal::DeleteActivity)
                            }
                            VK_SHIFT
                            | VK_LSHIFT
                            | VK_RSHIFT
                            | VK_LWIN
                            | VK_RWIN => None,
                            _ => Some(InputSignal::KeyActivity),
                        };
                        if let Some(signal) = signal {
                            let _ = tx.try_send(signal);
                        }
                    }
                }
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

unsafe extern "system" fn ll_mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let msg = wparam.0 as u32;
    if code >= 0 && matches!(
        msg,
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN | WM_MOUSEWHEEL | WM_MOUSEHWHEEL
    ) {
        INPUT_GENERATION.fetch_add(1, Ordering::Relaxed);
        let ctrl_held = CTRL_TAP.with(|tap| tap.borrow().held());
        update_ctrl_tap(ctrl_held, true);
        let alt_held = ALT_TAP.with(|tap| tap.borrow().held());
        update_alt_tap(alt_held, true);
        if matches!(
            msg,
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
        ) {
            let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
            if super::windows_overlay::is_visible_overlay_outside_point(ms.pt.x, ms.pt.y) {
                if let Some(tx) = SIGNAL_TX.get() {
                    let _ = tx.try_send(InputSignal::OutsideClick);
                }
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

fn make_key_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if key_up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

unsafe fn release_modifiers_and_send_combo(vk_key: VIRTUAL_KEY, select_all: bool) -> bool {
    let mut inputs = vec![
        // Release Alt/Shift/Ctrl first in case user pressed Alt+Enter or Alt+T
        make_key_input(VK_MENU, true),
        make_key_input(VK_LMENU, true),
        make_key_input(VK_RMENU, true),
        make_key_input(VK_SHIFT, true),
        make_key_input(VK_CONTROL, true),
    ];
    if select_all {
        inputs.extend([
            make_key_input(VK_CONTROL, false),
            make_key_input(VIRTUAL_KEY(0x41), false),
            make_key_input(VIRTUAL_KEY(0x41), true),
            make_key_input(VK_CONTROL, true),
        ]);
    }
    inputs.extend([
        make_key_input(VK_CONTROL, false),
        make_key_input(vk_key, false),
        make_key_input(vk_key, true),
        make_key_input(VK_CONTROL, true),
    ]);
    SendInput(&inputs, size_of::<INPUT>() as i32) == inputs.len() as u32
}

unsafe fn send_selection_copy() -> bool {
    let key = VIRTUAL_KEY(0x43);
    let inputs = [
        make_key_input(VK_CONTROL, false),
        make_key_input(key, false),
        make_key_input(key, true),
        make_key_input(VK_CONTROL, true),
    ];
    SendInput(&inputs, size_of::<INPUT>() as i32) == inputs.len() as u32
}

unsafe fn selection_focus() -> (HWND, HWND) {
    let foreground = GetForegroundWindow();
    let thread = GetWindowThreadProcessId(foreground, None);
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    if thread != 0 {
        let _ = GetGUIThreadInfo(thread, &mut info);
    }
    (foreground, info.hwndFocus)
}

// Browser fields can share a native window. A focus event also invalidates the
// old target, even if the next field contains exactly the same text.
fn focus_id(clipboard: bool) -> u64 {
    let (window, control) = unsafe { selection_focus() };
    if window.0.is_null() {
        return 0;
    }
    let mut id = DefaultHasher::new();
    (window.0, control.0, FOCUS_GENERATION.load(Ordering::Relaxed), clipboard).hash(&mut id);
    id.finish()
}

fn matches_replacement(ctx: &FocusedInputContext, app: &str, target: u64, source: &str) -> bool {
    target != 0
        && ctx.focus_id == target
        && !app.is_empty()
        && ctx.app_id == app
        && ctx.is_editable
        && !ctx.is_password
        && ctx.capability == ReadCapability::FullText
        && !source.is_empty()
        && ctx.text == source
}

unsafe fn clipboard_belongs_to(pid: u32) -> bool {
    let Ok(owner) = GetClipboardOwner() else {
        return false;
    };
    let mut owner_pid = 0;
    GetWindowThreadProcessId(owner, Some(&mut owner_pid));
    pid != 0 && (owner_pid == pid
        || (pid == std::process::id() && process_name_from_pid(owner_pid)
            .as_deref().is_some_and(|name| name.eq_ignore_ascii_case("msedgewebview2.exe"))))
}

impl PlatformBridge for WindowsBridge {
    fn get_focused_context(&self) -> Result<Option<FocusedInputContext>> {
        let _guard = self.uia_lock.lock().map_err(|_| anyhow!("UIA lock poisoned"))?;
        let target = focus_id(false);
        let (reply_tx, reply_rx) = std_mpsc::channel();
        self.uia_tx
            .try_send((UiaQueryKind::Focused, reply_tx))
            .map_err(|_| anyhow!("UIA worker busy or unavailable"))?;
        let mut focused = reply_rx
            .recv_timeout(Duration::from_millis(350))
            .map_err(|_| anyhow!("UIA query timed out"))??;
        if let Some(ctx) = &mut focused {
            ctx.focus_id = target;
        }
        Ok(focused)
    }

    fn start_watcher(&self, tx: Sender<InputSignal>) -> Result<()> {
        let _ = SIGNAL_TX.set(tx);
        thread::Builder::new()
            .name("echotype-win-hooks".to_string())
            .spawn(|| unsafe {
                let hook_focus = SetWinEventHook(
                    EVENT_SYSTEM_FOREGROUND,
                    EVENT_SYSTEM_FOREGROUND,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                );
                let hook_obj_focus = SetWinEventHook(
                    EVENT_OBJECT_FOCUS,
                    EVENT_OBJECT_FOCUS,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                );
                let hook_val = SetWinEventHook(
                    EVENT_OBJECT_VALUECHANGE,
                    EVENT_OBJECT_VALUECHANGE,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                );
                let hook_sel = SetWinEventHook(
                    EVENT_OBJECT_TEXTSELECTIONCHANGED,
                    EVENT_OBJECT_TEXTSELECTIONCHANGED,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                );
                let hook_ime = SetWinEventHook(
                    EVENT_OBJECT_IME_SHOW,
                    EVENT_OBJECT_IME_CHANGE,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                );
                let hook_ia2_text = SetWinEventHook(
                    IA2_EVENT_TEXT_INSERTED,
                    IA2_EVENT_TEXT_UPDATED,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                );
                let kb_hook: HHOOK =
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), None, 0)
                        .unwrap_or_default();
                let mouse_hook: HHOOK =
                    SetWindowsHookExW(WH_MOUSE_LL, Some(ll_mouse_proc), None, 0)
                        .unwrap_or_default();

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                if !hook_focus.is_invalid() {
                    let _ = windows::Win32::UI::Accessibility::UnhookWinEvent(hook_focus);
                }
                if !hook_obj_focus.is_invalid() {
                    let _ = windows::Win32::UI::Accessibility::UnhookWinEvent(hook_obj_focus);
                }
                if !hook_val.is_invalid() {
                    let _ = windows::Win32::UI::Accessibility::UnhookWinEvent(hook_val);
                }
                if !hook_sel.is_invalid() {
                    let _ = windows::Win32::UI::Accessibility::UnhookWinEvent(hook_sel);
                }
                if !hook_ime.is_invalid() {
                    let _ = windows::Win32::UI::Accessibility::UnhookWinEvent(hook_ime);
                }
                if !hook_ia2_text.is_invalid() {
                    let _ = windows::Win32::UI::Accessibility::UnhookWinEvent(hook_ia2_text);
                }
                if !kb_hook.is_invalid() {
                    let _ = windows::Win32::UI::WindowsAndMessaging::UnhookWindowsHookEx(kb_hook);
                }
                if !mouse_hook.is_invalid() {
                    let _ = windows::Win32::UI::WindowsAndMessaging::UnhookWindowsHookEx(mouse_hook);
                }
            })
            .context("Failed to spawn Windows hook thread")?;
        Ok(())
    }

    fn start_overlay_host(&self, action_tx: Sender<OverlayAction>) -> Result<()> {
        self.overlay_host.start(action_tx)
    }

    fn replace_text_checked(&self, translated: &str, source: &str, app_id: &str, target: u64) -> Result<()> {
        const CHANGED: &str = "输入框或原文已变化，已停止替换";
        let generation = INPUT_GENERATION.load(Ordering::Relaxed);
        let fallback = target == focus_id(true);
        let current = || {
            target != 0 && focus_id(fallback) == target
                && INPUT_GENERATION.load(Ordering::Relaxed) == generation
        };
        anyhow::ensure!(current(), CHANGED);

        // A clipboard capture already selected the original. Recheck only that
        // selection; never select all again after the user may have edited it.
        let live = if fallback {
            self.read_clipboard_input(false)?
        } else {
            self.get_focused_context()?
        };
        anyhow::ensure!(
            live.as_ref().is_some_and(|ctx| matches_replacement(ctx, app_id, target, source)),
            CHANGED
        );
        let _guard = self
            .clipboard_lock
            .lock()
            .map_err(|_| anyhow!("Clipboard lock poisoned"))?;

        let mut clipboard = Clipboard::new().context("Failed to open clipboard")?;
        let previous_text = clipboard.get_text().ok();
        anyhow::ensure!(current(), CHANGED);
        clipboard
            .set_text(translated.to_string())
            .context("Failed to write translation to clipboard")?;

        let written = unsafe { GetClipboardSequenceNumber() };
        let sent = current() && unsafe {
            GetClipboardSequenceNumber() == written
                && release_modifiers_and_send_combo(VIRTUAL_KEY(0x56), !fallback)
        };
        if sent {
            thread::sleep(Duration::from_millis(160));
        }
        if unsafe { GetClipboardSequenceNumber() } == written {
            if let Some(prev) = previous_text {
                let _ = clipboard.set_text(prev);
            }
        }
        anyhow::ensure!(sent, "焦点或剪贴板已改变，或当前应用未接受粘贴");
        Ok(())
    }

    fn capture_via_clipboard(&self) -> Result<Option<FocusedInputContext>> {
        self.read_clipboard_input(true)
    }

    fn capture_selected_text(&self) -> Result<Option<FocusedInputContext>> {
        let generation = INPUT_GENERATION.load(Ordering::Relaxed);
        let focus = unsafe { selection_focus() };
        let (fg_pid, fg_name) = unsafe { foreground_process_info() };
        let current = || INPUT_GENERATION.load(Ordering::Relaxed) == generation
            && unsafe { selection_focus() } == focus;
        if fg_pid == 0 || !current() {
            return Ok(None);
        }

        if let Ok(_guard) = self.uia_lock.lock() {
            let (reply_tx, reply_rx) = std_mpsc::channel();
            if self.uia_tx.try_send((UiaQueryKind::Selection, reply_tx)).is_ok() {
                if let Ok(Ok(Some(sel_ctx))) = reply_rx.recv_timeout(Duration::from_millis(250)) {
                    if sel_ctx.is_password {
                        return Ok(None);
                    }
                    if sel_ctx.capability == ReadCapability::FullText && !sel_ctx.text.trim().is_empty() {
                        return Ok(current().then_some(sel_ctx));
                    }
                }
            }
        }

        if let Ok(Some(focused)) = self.get_focused_context() {
            if focused.is_password {
                return Ok(None);
            }
        }

        let _guard = self
            .clipboard_lock
            .lock()
            .map_err(|_| anyhow!("Clipboard lock poisoned"))?;
        let cursor_rect = unsafe { cursor_anchor_rect() };
        let mut clipboard = Clipboard::new().context("Failed to open clipboard")?;
        let previous_text = clipboard.get_text().ok();
        let seq_before = unsafe { GetClipboardSequenceNumber() };

        // Let a configured combination finish without synthesizing releases for the user's keys.
        for _ in 0..20 {
            if !current() || unsafe { GetClipboardSequenceNumber() } != seq_before {
                return Ok(None);
            }
            if unsafe { !key_is_down(VK_CONTROL) && !other_modifiers_down() && !key_is_down(VIRTUAL_KEY(0x43)) } {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        if !current() || unsafe {
            GetClipboardSequenceNumber() != seq_before
                || key_is_down(VK_CONTROL) || other_modifiers_down()
                || key_is_down(VIRTUAL_KEY(0x43)) || !send_selection_copy()
        } {
            return Ok(None);
        }

        let Some(raw) = Self::read_copy(&mut clipboard, previous_text, seq_before, fg_pid, current) else {
            return Ok(None);
        };
        let clean = sanitize_uia_text(&raw);
        if clean.trim().is_empty() {
            return Ok(None);
        }

        Ok(Some(FocusedInputContext {
            app_id: fg_name,
            focus_id: 0,
            text: clean,
            placeholder_hint: None,
            input_rect: cursor_rect,
            is_password: false,
            is_editable: false,
            capability: ReadCapability::FullText,
        }))
    }

    fn copy_to_clipboard(&self, text: &str) -> Result<()> {
        let _guard = self
            .clipboard_lock
            .lock()
            .map_err(|_| anyhow!("Clipboard lock poisoned"))?;
        let mut clipboard = Clipboard::new().context("Failed to open clipboard")?;
        clipboard
            .set_text(text.to_string())
            .context("Failed to copy translation to clipboard")
    }

    fn has_active_selection(&self) -> Option<bool> {
        let Ok(_guard) = self.uia_lock.lock() else {
            return None;
        };
        let (reply_tx, reply_rx) = std_mpsc::channel();
        if self.uia_tx.try_send((UiaQueryKind::Selection, reply_tx)).is_err() {
            return None;
        }
        match reply_rx.recv_timeout(Duration::from_millis(120)) {
            Ok(Ok(Some(ctx))) if ctx.capability == ReadCapability::FullText => {
                Some(!ctx.text.trim().is_empty())
            }
            _ => None,
        }
    }

    fn render_overlay(&self, state: OverlayRenderState) -> Result<()> {
        self.overlay_host.render(state)
    }

    fn hide_native_overlay(&self, fade: bool) -> Result<()> {
        self.overlay_host.hide(fade)
    }

    fn check_permissions(&self) -> PermissionStatus {
        PermissionStatus {
            accessibility_granted: true,
            message: None,
        }
    }
}

pub fn sanitize_uia_text(raw: &str) -> String {
    raw.chars()
        .filter(|&c| c != '\u{200B}' && c != '\u{FEFF}' && c != '\u{FFFC}')
        .collect()
}

pub fn parse_aria_placeholder(aria_props: &str) -> Option<String> {
    for part in aria_props.split(';') {
        if let Some((k, v)) = part.split_once('=') {
            let key = k.trim();
            if key.eq_ignore_ascii_case("placeholder")
                || key.eq_ignore_ascii_case("aria-placeholder")
            {
                let val = v.trim();
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

pub fn resolve_extracted_text_and_hint(
    prefer_text_pattern: bool,
    explicitly_readonly: bool,
    value_text: Option<String>,
    text_pat_text: Option<String>,
    help_text: Option<&str>,
    elem_name: Option<&str>,
    aria_placeholder: Option<&str>,
) -> (Option<String>, Option<String>) {
    let base_hint = help_text
        .or(aria_placeholder)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if explicitly_readonly {
        return (None, base_hint);
    }

    if prefer_text_pattern {
        let value_explicitly_empty = value_text
            .as_deref()
            .map(|v| v.trim().is_empty())
            .unwrap_or(false);
        if value_explicitly_empty {
            if let Some(ref t) = text_pat_text {
                let trimmed = t.trim();
                if !trimmed.is_empty() && !t.contains('\n') && trimmed.chars().count() <= 100 {
                    return (Some(String::new()), Some(trimmed.to_string()));
                }
            }
        }
    }

    let is_non_empty = |opt: &Option<String>| {
        opt.as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
    };

    let extracted = if prefer_text_pattern {
        if is_non_empty(&text_pat_text) {
            text_pat_text
        } else if is_non_empty(&value_text) {
            value_text
        } else {
            text_pat_text.or(value_text)
        }
    } else if is_non_empty(&value_text) {
        value_text
    } else if is_non_empty(&text_pat_text) {
        text_pat_text
    } else {
        value_text.or(text_pat_text)
    };

    if let Some(ref txt) = extracted {
        let trimmed = txt.trim();
        if !trimmed.is_empty() {
            let matches_known_hint = [help_text, elem_name, aria_placeholder]
                .into_iter()
                .flatten()
                .map(str::trim)
                .filter(|h| !h.is_empty())
                .any(|h| h.eq_ignore_ascii_case(trimmed));
            if matches_known_hint {
                return (Some(String::new()), Some(trimmed.to_string()));
            }
        }
    }

    (extracted, base_hint)
}

pub fn compute_overlay_geometry(
    placement: OverlayPlacement,
    desired_w: i32,
    desired_h: i32,
    work: ScreenRect,
    input_width: Option<i32>,
    scale: f64,
) -> (i32, i32, i32, i32) {
    let s = scale.max(1.0);
    let hard_max_w_phys = ((680.0 * s).round() as i32).min((work.width - 24).max(1));
    let min_w_phys = ((140.0 * s).round() as i32).min(hard_max_w_phys);
    let upper_w = input_width
        .filter(|&width| width > 0)
        .map_or(hard_max_w_phys, |width| width.clamp(min_w_phys, hard_max_w_phys));
    let target_w = desired_w.clamp(min_w_phys, upper_w);

    let min_h_phys = (34.0 * s).round() as i32;
    let max_h_phys = ((260.0 * s).round() as i32).max(work.height / 2);
    let target_h = desired_h.clamp(min_h_phys, max_h_phys);

    let work_top = work.y;
    let work_left = work.x;
    let work_bottom = work.y + work.height;
    let work_right = work.x + work.width;

    let (mut target_x, mut target_y) = match placement {
        OverlayPlacement::Anchor(anchor_opt) => {
            let anchor = anchor_opt.unwrap_or(ScreenRect {
                x: work_left + 400,
                y: work_top + 400,
                width: 440,
                height: 40,
            });
            let x = anchor.x;
            let mut y = anchor.y - target_h - OVERLAY_GAP_PX;
            if y < work_top + 8 {
                y = anchor.y + anchor.height + OVERLAY_GAP_PX;
            }
            (x, y)
        }
        OverlayPlacement::Pinned(px, py, _) => (px, py),
    };

    if target_y + target_h > work_bottom - 8 {
        target_y = (work_bottom - target_h - 8).max(work_top + 8);
    }
    if target_y < work_top + 8 {
        target_y = work_top + 8;
    }
    if target_x + target_w > work_right - 8 {
        target_x = (work_right - target_w - 8).max(work_left + 8);
    }
    if target_x < work_left + 8 {
        target_x = work_left + 8;
    }

    (target_x, target_y, target_w, target_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_bound_enter_combinations_suppress_the_plain_enter_signal() {
        assert_eq!(accept_enter_mask("Alt+Enter"), Modifiers::ALT.bits());
        assert_eq!(accept_enter_mask("Ctrl+Shift+Enter"), (Modifiers::CONTROL | Modifiers::SHIFT).bits());
        assert_eq!(accept_enter_mask("Ctrl+T"), 0);
        assert_eq!(accept_enter_mask(""), 0);
    }

    #[test]
    fn replacement_requires_the_same_editable_field_and_entire_original() {
        let mut ctx = FocusedInputContext {
            app_id: "editor.exe".into(),
            focus_id: 11,
            text: "  开会\r\n十点 ".into(),
            placeholder_hint: None,
            input_rect: None,
            is_password: false,
            is_editable: true,
            capability: ReadCapability::FullText,
        };
        let source = ctx.text.clone();
        let matches = |live: &FocusedInputContext| matches_replacement(live, "editor.exe", 11, &source);
        assert!(matches(&ctx));
        assert!(!matches_replacement(&ctx, "editor.exe", 11, source.trim()));
        assert!(!matches_replacement(&ctx, "editor.exe", 12, &source));
        assert!(!matches_replacement(&ctx, "other.exe", 11, &source));
        ctx.is_password = true;
        assert!(!matches(&ctx));
        ctx.is_password = false;
        ctx.is_editable = false;
        assert!(!matches(&ctx));
        ctx.is_editable = true;
        ctx.capability = ReadCapability::Unsupported;
        assert!(!matches(&ctx));
        ctx.capability = ReadCapability::FullText;
        ctx.text.push_str("改到下午");
        assert!(!matches(&ctx));
    }

    #[test]
    fn missed_keyup_does_not_block_the_next_ctrl_tap() {
        // VK 0 is never physically pressed. Seed the stale state a lost key-up leaves.
        HELD_KEYS.with(|keys| keys.borrow_mut()[0] = true);
        let mut tap = CtrlTap::default();
        tap.update(1, other_keys_held(), 100);
        assert!(matches!(
            tap.update(0, other_keys_held(), 160),
            Some(InputSignal::CtrlSoloTap(160))
        ));
        HELD_KEYS.with(|keys| assert!(!keys.borrow()[0]));
    }

    #[test]
    fn busy_uia_worker_does_not_block_the_input_loop() {
        let (uia_tx, _rx) = std_mpsc::sync_channel(1);
        uia_tx
            .try_send((UiaQueryKind::Focused, std_mpsc::channel().0))
            .unwrap();
        let bridge = WindowsBridge {
            uia_tx,
            uia_lock: Mutex::new(()),
            clipboard_lock: Mutex::new(()),
            overlay_host: NativeOverlayHost::new(),
        };
        let (done_tx, done_rx) = std_mpsc::channel();
        thread::spawn(move || {
            let unavailable = bridge.get_focused_context().is_err()
                && bridge.has_active_selection().is_none();
            let _ = done_tx.send(unavailable);
        });
        assert!(done_rx.recv_timeout(Duration::from_secs(1)).unwrap());
    }

    #[test]
    fn overlay_geometry_caps_width_and_flips_on_top_overflow() {
        let work = ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        };
        let wide_input = ScreenRect {
            x: 200,
            y: 400,
            width: 680,
            height: 44,
        };
        // Content-adaptive width respects desired_w up to anchor.width
        let (x, y, w, h) = compute_overlay_geometry(
            OverlayPlacement::Anchor(Some(wide_input)),
            340,
            38,
            work,
            Some(wide_input.width),
            1.0,
        );
        assert_eq!((x, y, w, h), (200, 354, 340, 38));

        let ordinary_input = ScreenRect { width: 320, ..wide_input };
        for (desired, expected) in [(120, 140), (185, 185), (600, 320)] {
            let (_, _, width, _) = compute_overlay_geometry(
                OverlayPlacement::Anchor(Some(ordinary_input)),
                desired,
                38,
                work,
                Some(ordinary_input.width),
                1.0,
            );
            assert_eq!(width, expected);
        }

        // A narrow high-DPI field uses the minimum of 140 logical pixels.
        let tiny_anchor = ScreenRect {
            x: 100,
            y: 12,
            width: 180,
            height: 36,
        };
        let (x2, y2, w2, _h2) = compute_overlay_geometry(
            OverlayPlacement::Anchor(Some(tiny_anchor)),
            300,
            48,
            work,
            Some(tiny_anchor.width),
            1.5,
        );
        assert_eq!(x2, 100);
        assert_eq!(y2, 56);
        assert_eq!(w2, 210);

        let (_x3, _y3, w3, _h3) = compute_overlay_geometry(
            OverlayPlacement::Anchor(Some(tiny_anchor)),
            700,
            48,
            work,
            Some(tiny_anchor.width),
            1.5,
        );
        assert_eq!(w3, 210);

        // Multi-line height expands upward cleanly
        let (x4, y4, w4, h4) = compute_overlay_geometry(
            OverlayPlacement::Anchor(Some(wide_input)),
            600,
            84,
            work,
            Some(wide_input.width),
            1.0,
        );
        assert_eq!((x4, y4, w4, h4), (200, 308, 600, 84));

        // Dragging preserves the cap from the input while keeping the pinned position.
        let (px, py, pw, ph) = compute_overlay_geometry(
            OverlayPlacement::Pinned(750, 180, Some(tiny_anchor)),
            480,
            96,
            work,
            Some(tiny_anchor.width),
            1.0,
        );
        assert_eq!((px, py, pw, ph), (750, 180, 180, 96));
    }

    #[test]
    fn host_app_id_maps_webview2_to_foreground_host() {
        assert_eq!(
            resolve_host_app_id(
                Some("msedgewebview2.exe".into()),
                4242,
                4242,
                "echotype.exe"
            ),
            "echotype.exe"
        );
        assert_eq!(
            resolve_host_app_id(Some("msedgewebview2.exe".into()), 4242, 4242, ""),
            "echotype.exe"
        );
        assert_eq!(
            resolve_host_app_id(
                Some("msedgewebview2.exe".into()),
                9999,
                4242,
                "ms-teams.exe"
            ),
            "ms-teams.exe"
        );
        assert_eq!(
            resolve_host_app_id(Some("chrome.exe".into()), 9999, 4242, "chrome.exe"),
            "chrome.exe"
        );
    }

    #[test]
    fn sanitize_uia_text_strips_zero_width_and_object_chars() {
        assert_eq!(
            sanitize_uia_text("\u{FEFF}hello\u{200B} world\u{FFFC}"),
            "hello world"
        );
        assert_eq!(sanitize_uia_text("\u{200B}"), "");
    }

    #[test]
    fn detects_uia_aria_placeholder_and_empty_value_pattern_hint() {
        assert_eq!(
            parse_aria_placeholder("multiline=true;placeholder=Work with Codex;readonly=false"),
            Some("Work with Codex".to_string())
        );
        assert_eq!(
            parse_aria_placeholder("aria-placeholder=Ask anything..."),
            Some("Ask anything...".to_string())
        );
        assert_eq!(parse_aria_placeholder("multiline=true"), None);

        // Electron/Chromium contenteditable: ValuePattern="" while TextPattern exposes placeholder span
        let (text, hint) = resolve_extracted_text_and_hint(
            true,
            false,
            Some(String::new()),
            Some("Work with Codex".to_string()),
            None,
            None,
            None,
        );
        assert_eq!(text.as_deref(), Some(""));
        assert_eq!(hint.as_deref(), Some("Work with Codex"));

        // Notepad Document without ValuePattern (None) must still extract TextPattern text normally
        let (doc_text, _) = resolve_extracted_text_and_hint(
            true,
            false,
            None,
            Some("你好世界".to_string()),
            None,
            None,
            None,
        );
        assert_eq!(doc_text.as_deref(), Some("你好世界"));

        // Real typed text alongside non-empty ValuePattern extracts TextPattern text
        let (real_text, _) = resolve_extracted_text_and_hint(
            true,
            false,
            Some("Work with Codex".to_string()),
            Some("Work with Codex".to_string()),
            None,
            Some("Work with Codex"),
            None,
        );
        // Matched elem_name ("Work with Codex") is also caught as hint
        assert_eq!(real_text.as_deref(), Some(""));

        let (typed_text, _) = resolve_extracted_text_and_hint(
            true,
            false,
            Some("帮我重构代码".to_string()),
            Some("帮我重构代码".to_string()),
            None,
            Some("Work with Codex"),
            Some("Work with Codex"),
        );
        assert_eq!(typed_text.as_deref(), Some("帮我重构代码"));

        // Empty TextPattern should not shadow non-empty ValuePattern when prefer_text_pattern is true
        let (fallback_val, _) = resolve_extracted_text_and_hint(
            true,
            false,
            Some("你好".to_string()),
            Some(String::new()),
            None,
            None,
            None,
        );
        assert_eq!(fallback_val.as_deref(), Some("你好"));
    }
}
