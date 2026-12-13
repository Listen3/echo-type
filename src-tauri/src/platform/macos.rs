use std::cell::RefCell;
use std::ffi::{c_char, CStr, CString};
use std::sync::{Mutex, OnceLock};

use anyhow::{anyhow, Result};
use tokio::sync::mpsc::Sender;

use super::ctrl_tap::{CtrlTap, TapKind};
use super::{
    macos_overlay, FocusedInputContext, InputSignal, OverlayAction, OverlayRenderState,
    PermissionStatus, PlatformBridge, ReadCapability, ScreenRect,
};

thread_local! {
    static CTRL_TAP: RefCell<CtrlTap> = RefCell::default();
    static ALT_TAP: RefCell<CtrlTap> = RefCell::default();
    static COMMAND_TAP: RefCell<CtrlTap> = RefCell::default();
}

static SIGNALS: OnceLock<Sender<InputSignal>> = OnceLock::new();

#[repr(C)]
#[derive(Default)]
pub(super) struct NativeRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl From<ScreenRect> for NativeRect {
    fn from(rect: ScreenRect) -> Self {
        Self {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
        }
    }
}

#[repr(C)]
#[derive(Default)]
struct NativeInput {
    app_id: *mut c_char,
    text: *mut c_char,
    placeholder: *mut c_char,
    rect: NativeRect,
    secure: bool,
    editable: bool,
}

extern "C" {
    fn echo_ax_trusted() -> bool;
    fn echo_system_dark() -> bool;
    fn echo_watch(
        callback: extern "C" fn(i32),
        control: extern "C" fn(u8, u8, bool, u64),
    );
    fn echo_read_input(output: *mut NativeInput, copy: bool) -> bool;
    fn echo_read_selection(output: *mut NativeInput) -> bool;
    fn echo_has_selection() -> i32;
    fn echo_copy_clipboard(text: *const u8, length: usize) -> bool;
    fn echo_free_input(input: *mut NativeInput);
    fn echo_replace_input(
        text: *const u8,
        length: usize,
        expected: *const u8,
        expected_length: usize,
        expected_app: *const c_char,
    ) -> bool;
}

impl Drop for NativeInput {
    fn drop(&mut self) {
        // The native bridge owns and frees all three strings.
        unsafe { echo_free_input(self) };
    }
}

pub(crate) fn system_prefers_dark() -> bool {
    unsafe { echo_system_dark() }
}

extern "C" fn signal_received(signal: i32) {
    let signal = match signal {
        0 => InputSignal::ForegroundChanged,
        1 => InputSignal::FocusChanged,
        2 => InputSignal::ValueChanged,
        3 => InputSignal::TextSelectionChanged,
        4 => InputSignal::ImeComposing,
        5 => InputSignal::ImeChanged,
        6 => InputSignal::ImeEnded,
        7 => InputSignal::KeyActivity,
        8 => InputSignal::DeleteActivity,
        9 => InputSignal::EnterPressed,
        10 => InputSignal::EscapePressed,
        11 => InputSignal::OutsideClick,
        _ => return,
    };
    if let Some(tx) = SIGNALS.get() {
        let _ = tx.try_send(signal);
    }
}

extern "C" fn control_changed(kind: u8, held: u8, other_input: bool, timestamp_ms: u64) {
    let signal = match kind {
        0 => CTRL_TAP.with(|tap| {
            tap.borrow_mut()
                .update_for(TapKind::Ctrl, held, other_input, timestamp_ms)
        }),
        1 => ALT_TAP.with(|tap| {
            tap.borrow_mut()
                .update_for(TapKind::Alt, held, other_input, timestamp_ms)
        }),
        2 => COMMAND_TAP.with(|tap| {
            tap.borrow_mut()
                .update_for(TapKind::Command, held, other_input, timestamp_ms)
        }),
        _ => None,
    };
    if let (Some(tx), Some(signal)) = (SIGNALS.get(), signal) {
        let _ = tx.try_send(signal);
    }
}

pub struct MacosBridge {
    clipboard: Mutex<()>,
}

impl MacosBridge {
    pub fn new() -> Self {
        Self {
            clipboard: Mutex::new(()),
        }
    }

    fn write_input(
        &self,
        translated: &str,
        source: Option<&str>,
        app_id: Option<&str>,
    ) -> Result<()> {
        let _guard = self
            .clipboard
            .lock()
            .map_err(|_| anyhow!("macOS 剪贴板暂不可用"))?;
        let app_id = app_id.map(CString::new).transpose()?;
        let (expected, expected_length) =
            source.map_or((std::ptr::null(), 0), |s| (s.as_ptr(), s.len()));
        let replaced = unsafe {
            echo_replace_input(
                translated.as_ptr(),
                translated.len(),
                expected,
                expected_length,
                app_id.as_ref().map_or(std::ptr::null(), |id| id.as_ptr()),
            )
        };
        if replaced {
            Ok(())
        } else {
            Err(anyhow!(
                "无法替换。请确认原输入内容和焦点未变化，并检查辅助功能权限"
            ))
        }
    }

    fn read_input(&self, copy: bool) -> Option<FocusedInputContext> {
        let mut input = NativeInput::default();
        if !unsafe { echo_read_input(&mut input, copy) } {
            return None;
        }
        Self::convert_native_input(&input)
    }

    fn convert_native_input(input: &NativeInput) -> Option<FocusedInputContext> {
        let read = |ptr: *const c_char| {
            if ptr.is_null() {
                return None;
            }
            // Pointers are NUL-terminated UTF-8 and valid until NativeInput drops.
            Some(
                unsafe { CStr::from_ptr(ptr) }
                    .to_string_lossy()
                    .into_owned(),
            )
        };
        let rect = &input.rect;
        Some(FocusedInputContext {
            app_id: read(input.app_id).unwrap_or_default(),
            text: read(input.text).unwrap_or_default(),
            placeholder_hint: read(input.placeholder),
            input_rect: (rect.width > 0 && rect.height > 0).then_some(ScreenRect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            }),
            is_password: input.secure,
            is_editable: input.editable,
            capability: if input.text.is_null() {
                ReadCapability::Unsupported
            } else {
                ReadCapability::FullText
            },
        })
    }
}

impl PlatformBridge for MacosBridge {
    fn get_focused_context(&self) -> Result<Option<FocusedInputContext>> {
        Ok(self.read_input(false))
    }

    fn start_watcher(&self, tx: Sender<InputSignal>) -> Result<()> {
        SIGNALS
            .set(tx)
            .map_err(|_| anyhow!("macOS input watcher already started"))?;
        unsafe { echo_watch(signal_received, control_changed) };
        Ok(())
    }

    fn start_overlay_host(&self, action_tx: Sender<OverlayAction>) -> Result<()> {
        macos_overlay::start(action_tx)
    }

    fn replace_text(&self, translated: &str) -> Result<()> {
        self.write_input(translated, None, None)
    }

    fn replace_text_checked(&self, translated: &str, source: &str, app_id: &str) -> Result<()> {
        self.write_input(translated, Some(source), Some(app_id))
    }

    fn capture_via_clipboard(&self) -> Result<Option<FocusedInputContext>> {
        let _guard = self
            .clipboard
            .lock()
            .map_err(|_| anyhow!("macOS 剪贴板暂不可用"))?;
        Ok(self
            .read_input(true)
            .filter(|ctx| !ctx.is_password && !ctx.text.trim().is_empty()))
    }

    fn capture_selected_text(&self) -> Result<Option<FocusedInputContext>> {
        let _guard = self
            .clipboard
            .lock()
            .map_err(|_| anyhow!("macOS 剪贴板暂不可用"))?;
        let mut input = NativeInput::default();
        if !unsafe { echo_read_selection(&mut input) } {
            return Ok(None);
        }
        Ok(Self::convert_native_input(&input)
            .filter(|ctx| !ctx.is_password && !ctx.text.trim().is_empty()))
    }

    fn copy_to_clipboard(&self, text: &str) -> Result<()> {
        let _guard = self
            .clipboard
            .lock()
            .map_err(|_| anyhow!("macOS 剪贴板暂不可用"))?;
        let ok = unsafe { echo_copy_clipboard(text.as_ptr(), text.len()) };
        if ok {
            Ok(())
        } else {
            Err(anyhow!("无法复制译文到剪贴板"))
        }
    }

    fn has_active_selection(&self) -> Option<bool> {
        match unsafe { echo_has_selection() } {
            1 => Some(true),
            0 => Some(false),
            _ => None,
        }
    }

    fn render_overlay(&self, state: OverlayRenderState) -> Result<()> {
        macos_overlay::render(state);
        Ok(())
    }

    fn hide_native_overlay(&self, fade: bool) -> Result<()> {
        macos_overlay::hide(fade);
        Ok(())
    }

    fn check_permissions(&self) -> PermissionStatus {
        let accessibility_granted = unsafe { echo_ax_trusted() };
        PermissionStatus {
            accessibility_granted,
            message: None,
        }
    }
}
