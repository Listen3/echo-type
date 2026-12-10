use anyhow::{anyhow, Context, Result};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{mpsc as std_mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::Sender;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextLayout, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetMonitorInfoW,
    MonitorFromPoint, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
    GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowLongPtrW, GetWindowRect,
    IsWindowVisible, KillTimer, LoadCursorW, PostMessageW, RegisterClassExW, SetCursor,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TrackPopupMenuEx,
    TranslateMessage, UpdateLayeredWindow, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HCURSOR, HMENU,
    HWND_TOPMOST, IDC_ARROW, IDC_HAND, IDC_SIZEALL, MA_NOACTIVATE, MF_CHECKED, MF_GRAYED,
    MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TPM_TOPALIGN, ULW_ALPHA, WM_APP, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_NULL, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::config::UiTheme;
use crate::platform::windows::{compute_overlay_geometry, foreground_window_rect, monotonic_ms};
use crate::platform::{NativeOverlayStatus, OverlayAction, OverlayPlacement, OverlayRenderState, ScreenRect};

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_APP_UPDATE: u32 = WM_APP + 1;
const WM_APP_HIDE: u32 = WM_APP + 2;
const WM_APP_FADE_HIDE: u32 = WM_APP + 3;
const TIMER_BREATHE: usize = 1;
const TIMER_FADEOUT: usize = 2;
const TIMER_COPIED: usize = 3;
const SHADOW_PAD: f32 = 4.0;

static OVERLAY_MENU_OPEN: AtomicBool = AtomicBool::new(false);
static OVERLAY_MENU_SUPPRESS_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
static OVERLAY_HWND: AtomicIsize = AtomicIsize::new(0);

pub(crate) fn is_overlay_menu_suppressing_focus() -> bool {
    OVERLAY_MENU_OPEN.load(Ordering::Acquire)
        || monotonic_ms() < OVERLAY_MENU_SUPPRESS_UNTIL_MS.load(Ordering::Acquire)
}

pub(crate) fn is_visible_overlay_outside_point(x: i32, y: i32) -> bool {
    if is_overlay_menu_suppressing_focus() {
        return false;
    }
    let raw = OVERLAY_HWND.load(Ordering::Acquire);
    if raw == 0 {
        return false;
    }
    let hwnd = HWND(raw as *mut c_void);
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        let mut rc = RECT::default();
        if GetWindowRect(hwnd, &mut rc).is_err() {
            return false;
        }
        x < rc.left || x > rc.right || y < rc.top || y > rc.bottom
    }
}

const MENU_CMD_COPY: usize = 1001;
const MENU_CMD_ACCEPT: usize = 1002;
const MENU_CMD_RETRANSLATE: usize = 1003;
const MENU_CMD_TOGGLE_ECHO: usize = 1004;
const MENU_CMD_PAUSE: usize = 1005;
const MENU_CMD_EXCLUDE_APP: usize = 1006;
const MENU_CMD_RESET_PIN: usize = 1007;
const MENU_CMD_OPEN_SETTINGS: usize = 1008;
const MENU_CMD_DISMISS: usize = 1009;
const MENU_CMD_LANG_BASE: usize = 1100;

const MENU_LANGS: &[(&str, &str)] = &[
    ("zh", "中文 (ZH)"),
    ("en", "English (EN)"),
    ("ja", "日本語 (JA)"),
    ("ko", "한국어 (KO)"),
    ("fr", "Français (FR)"),
    ("de", "Deutsch (DE)"),
    ("es", "Español (ES)"),
];

fn truncate_app_label(app_id: &str) -> String {
    let trimmed = app_id.trim();
    if trimmed.chars().count() <= 28 {
        trimmed.to_string()
    } else {
        let prefix: String = trimmed.chars().take(27).collect();
        format!("{}…", prefix)
    }
}

fn append_menu_str(menu: HMENU, flags: u32, id: usize, text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = AppendMenuW(
            menu,
            windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS(flags),
            id,
            PCWSTR(wide.as_ptr()),
        );
    }
}

unsafe fn show_overlay_context_menu(hwnd: HWND, st: &mut WindowState) {
    let Some(state) = st.current_state.clone() else {
        return;
    };
    let Ok(menu) = CreatePopupMenu() else {
        return;
    };
    let Ok(lang_submenu) = CreatePopupMenu() else {
        let _ = DestroyMenu(menu);
        return;
    };

    let is_ready = state.status == NativeOverlayStatus::Ready;
    let is_translating = state.status == NativeOverlayStatus::Translating;

    let copy_flags = if is_ready {
        MF_STRING.0
    } else {
        MF_STRING.0 | MF_GRAYED.0
    };
    append_menu_str(menu, copy_flags, MENU_CMD_COPY, "复制译文");

    if !state.read_only {
        let accept_flags = if is_ready {
            MF_STRING.0
        } else {
            MF_STRING.0 | MF_GRAYED.0
        };
        append_menu_str(menu, accept_flags, MENU_CMD_ACCEPT, "替换原文");
    }

    let retranslate_flags = if is_translating {
        MF_STRING.0 | MF_GRAYED.0
    } else {
        MF_STRING.0
    };
    append_menu_str(menu, retranslate_flags, MENU_CMD_RETRANSLATE, "重新翻译");

    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

    let cur_lang = state.target_lang.trim().to_ascii_lowercase();
    for (idx, (code, label)) in MENU_LANGS.iter().enumerate() {
        let checked = if cur_lang == *code
            || (*code == "zh" && (cur_lang == "zh-cn" || cur_lang == "zh-hans"))
        {
            MF_CHECKED.0
        } else {
            0
        };
        append_menu_str(
            lang_submenu,
            MF_STRING.0 | checked,
            MENU_CMD_LANG_BASE + idx,
            label,
        );
    }
    append_menu_str(menu, MF_POPUP.0, lang_submenu.0 as usize, "翻译为");

    let echo_label = if state.echo_mode {
        "关闭回声模式（改用快捷键）"
    } else {
        "开启回声模式"
    };
    append_menu_str(menu, MF_STRING.0, MENU_CMD_TOGGLE_ECHO, echo_label);
    append_menu_str(menu, MF_STRING.0, MENU_CMD_PAUSE, "暂停实时监听");

    let has_app = state
        .current_app_id
        .as_ref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    let is_pinned = matches!(state.placement, OverlayPlacement::Pinned(_, _, _));
    if has_app || is_pinned {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        if let Some(ref app_id) = state.current_app_id {
            if !app_id.trim().is_empty() {
                append_menu_str(
                    menu,
                    MF_STRING.0,
                    MENU_CMD_EXCLUDE_APP,
                    &format!("不在「{}」中自动翻译", truncate_app_label(app_id)),
                );
            }
        }
        if is_pinned {
            append_menu_str(menu, MF_STRING.0, MENU_CMD_RESET_PIN, "取消置顶（恢复跟随）");
        }
    }

    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    append_menu_str(menu, MF_STRING.0, MENU_CMD_OPEN_SETTINGS, "打开设置…");
    append_menu_str(menu, MF_STRING.0, MENU_CMD_DISMISS, "关闭悬浮框");

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let prev_fg = GetForegroundWindow();
    OVERLAY_MENU_OPEN.store(true, Ordering::Release);
    let _ = SetForegroundWindow(hwnd);

    let cmd = TrackPopupMenuEx(
        menu,
        (TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON).0,
        pt.x,
        pt.y,
        hwnd,
        None,
    )
    .0 as usize;

    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);

    if cmd != MENU_CMD_OPEN_SETTINGS && !prev_fg.0.is_null() && prev_fg != hwnd {
        let _ = SetForegroundWindow(prev_fg);
    }
    OVERLAY_MENU_SUPPRESS_UNTIL_MS.store(monotonic_ms() + 180, Ordering::Release);
    OVERLAY_MENU_OPEN.store(false, Ordering::Release);

    if cmd == 0 {
        return;
    }
    if cmd >= MENU_CMD_LANG_BASE && cmd < MENU_CMD_LANG_BASE + MENU_LANGS.len() {
        let code = MENU_LANGS[cmd - MENU_CMD_LANG_BASE].0.to_string();
        let _ = st.action_tx.try_send(OverlayAction::SetTargetLang(code));
        return;
    }
    match cmd {
        MENU_CMD_COPY => {
            if state.read_only {
                st.copied_until = Some(Instant::now() + Duration::from_millis(1200));
                SetTimer(hwnd, TIMER_COPIED, 1250, None);
                render_current_frame(hwnd, st);
            }
            let _ = st.action_tx.try_send(OverlayAction::Copy);
        }
        MENU_CMD_ACCEPT => {
            let _ = st.action_tx.try_send(OverlayAction::Accept);
        }
        MENU_CMD_RETRANSLATE => {
            let _ = st.action_tx.try_send(OverlayAction::Retranslate);
        }
        MENU_CMD_TOGGLE_ECHO => {
            let _ = st.action_tx.try_send(OverlayAction::ToggleEchoMode);
        }
        MENU_CMD_PAUSE => {
            let _ = st.action_tx.try_send(OverlayAction::PauseListening);
        }
        MENU_CMD_EXCLUDE_APP => {
            let _ = st.action_tx.try_send(OverlayAction::ExcludeCurrentApp);
        }
        MENU_CMD_RESET_PIN => {
            let _ = st.action_tx.try_send(OverlayAction::ResetPin);
        }
        MENU_CMD_OPEN_SETTINGS => {
            let _ = st.action_tx.try_send(OverlayAction::OpenSettings);
        }
        MENU_CMD_DISMISS => {
            let _ = st.action_tx.try_send(OverlayAction::Dismiss);
        }
        _ => {}
    }
}
const ERROR_COLOR: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.94,
    g: 0.27,
    b: 0.27,
    a: 0.95,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DipRect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl DipRect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }

    fn to_d2d(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.left,
            top: self.top,
            right: self.right,
            bottom: self.bottom,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct OverlayPalette {
    pub shell_bg: D2D1_COLOR_F,
    pub shell_border: D2D1_COLOR_F,
    pub text_color: D2D1_COLOR_F,
    pub muted_color: D2D1_COLOR_F,
    pub btn_bg: D2D1_COLOR_F,
    pub btn_text: D2D1_COLOR_F,
    pub loading_accent: D2D1_COLOR_F,
    pub radius: f32,
    pub min_height: f32,
}

const fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: (r as f32) / 255.0,
        g: (g as f32) / 255.0,
        b: (b as f32) / 255.0,
        a,
    }
}

pub fn overlay_theme_palette(theme: UiTheme) -> OverlayPalette {
    match theme {
        UiTheme::NativeLight => OverlayPalette {
            shell_bg: rgba(0xff, 0xff, 0xff, 1.0),
            shell_border: rgba(0xe4, 0xe4, 0xe7, 1.0),
            text_color: rgba(0x27, 0x27, 0x2a, 1.0),
            muted_color: rgba(0x9c, 0xa3, 0xaf, 1.0),
            btn_bg: rgba(0xf4, 0xf4, 0xf5, 1.0),
            btn_text: rgba(0x52, 0x52, 0x5b, 1.0),
            loading_accent: rgba(0x71, 0x71, 0x7a, 1.0),
            radius: 8.0,
            min_height: 32.0,
        },
        UiTheme::WarmPaper => OverlayPalette {
            shell_bg: rgba(0xfa, 0xf8, 0xf4, 1.0),
            shell_border: rgba(0xe5, 0xe0, 0xd5, 1.0),
            text_color: rgba(0x29, 0x25, 0x24, 1.0),
            muted_color: rgba(0xa8, 0xa2, 0x9e, 1.0),
            btn_bg: rgba(0xef, 0xec, 0xe4, 1.0),
            btn_text: rgba(0x57, 0x53, 0x4e, 1.0),
            loading_accent: rgba(0x78, 0x71, 0x6c, 1.0),
            radius: 7.0,
            min_height: 32.0,
        },
        UiTheme::RoseDawn => OverlayPalette {
            shell_bg: rgba(0xfa, 0xf4, 0xed, 1.0),
            shell_border: rgba(0xe2, 0xd6, 0xcf, 1.0),
            text_color: rgba(0x57, 0x52, 0x79, 1.0),
            muted_color: rgba(0x98, 0x93, 0xa5, 1.0),
            btn_bg: rgba(0xf2, 0xe9, 0xe1, 1.0),
            btn_text: rgba(0xb4, 0x63, 0x7a, 1.0),
            loading_accent: rgba(0xb4, 0x63, 0x7a, 1.0),
            radius: 8.0,
            min_height: 32.0,
        },
        UiTheme::MatchaLight => OverlayPalette {
            shell_bg: rgba(0xf3, 0xf8, 0xf4, 1.0),
            shell_border: rgba(0xcd, 0xe0, 0xd3, 1.0),
            text_color: rgba(0x1e, 0x35, 0x2b, 1.0),
            muted_color: rgba(0x6d, 0x8a, 0x7b, 1.0),
            btn_bg: rgba(0xe2, 0xef, 0xe6, 1.0),
            btn_text: rgba(0x2d, 0x6a, 0x4f, 1.0),
            loading_accent: rgba(0x2d, 0x6a, 0x4f, 1.0),
            radius: 8.0,
            min_height: 32.0,
        },
        UiTheme::Dracula => OverlayPalette {
            shell_bg: rgba(0x24, 0x26, 0x32, 1.0),
            shell_border: rgba(0x3b, 0x3f, 0x54, 1.0),
            text_color: rgba(0xf8, 0xf8, 0xf2, 1.0),
            muted_color: rgba(0x92, 0x9b, 0xc2, 1.0),
            btn_bg: rgba(0x34, 0x37, 0x46, 1.0),
            btn_text: rgba(0xbd, 0x93, 0xf9, 1.0),
            loading_accent: rgba(0xbd, 0x93, 0xf9, 1.0),
            radius: 8.0,
            min_height: 32.0,
        },
        UiTheme::Ghost => OverlayPalette {
            shell_bg: rgba(0x1a, 0x1a, 0x1d, 0.86),
            shell_border: rgba(0xff, 0xff, 0xff, 0.14),
            text_color: rgba(0xf4, 0xf4, 0xf5, 0.94),
            muted_color: rgba(0xa1, 0xa1, 0xaa, 0.78),
            btn_bg: rgba(0xff, 0xff, 0xff, 0.12),
            btn_text: rgba(0xd4, 0xd4, 0xd8, 0.90),
            loading_accent: rgba(0xe4, 0xe4, 0xe7, 0.85),
            radius: 6.0,
            min_height: 32.0,
        },
        UiTheme::MidnightInk => OverlayPalette {
            shell_bg: rgba(0x1b, 0x1f, 0x26, 1.0),
            shell_border: rgba(0x2b, 0x32, 0x3d, 1.0),
            text_color: rgba(0xd8, 0xde, 0xe9, 1.0),
            muted_color: rgba(0x6d, 0x78, 0x8a, 1.0),
            btn_bg: rgba(0x27, 0x2d, 0x37, 1.0),
            btn_text: rgba(0x9a, 0xa5, 0xb5, 1.0),
            loading_accent: rgba(0x94, 0xa3, 0xb8, 1.0),
            radius: 8.0,
            min_height: 32.0,
        },
        UiTheme::GruvboxDark => OverlayPalette {
            shell_bg: rgba(0x28, 0x28, 0x28, 1.0),
            shell_border: rgba(0x50, 0x49, 0x45, 1.0),
            text_color: rgba(0xeb, 0xdb, 0xb2, 1.0),
            muted_color: rgba(0xa8, 0x99, 0x84, 1.0),
            btn_bg: rgba(0x3c, 0x38, 0x36, 1.0),
            btn_text: rgba(0xfa, 0xbd, 0x2f, 1.0),
            loading_accent: rgba(0xfa, 0xbd, 0x2f, 1.0),
            radius: 8.0,
            min_height: 32.0,
        },
    }
}

pub fn resolve_windows_font_name(id: &str) -> &'static str {
    match id.trim().to_ascii_lowercase().as_str() {
        "pingfang" => "DengXian",
        "serif" => "KaiTi",
        "mono" => "Cascadia Mono",
        "segoe" => "Segoe UI",
        _ => "Microsoft YaHei UI",
    }
}

pub fn lang_short_label(code: &str) -> String {
    match code.trim().to_ascii_lowercase().as_str() {
        "en" => "EN".to_string(),
        "zh" | "zh-cn" | "zh-hans" => "中".to_string(),
        "ja" => "JA".to_string(),
        "ko" => "KO".to_string(),
        "fr" => "FR".to_string(),
        "de" => "DE".to_string(),
        "es" => "ES".to_string(),
        other => other.to_ascii_uppercase(),
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct HitTargets {
    pub lang_rect: Option<DipRect>,
    pub text_rect: Option<DipRect>,
    pub use_rect: Option<DipRect>,
    pub copy_rect: Option<DipRect>,
    pub close_rect: Option<DipRect>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitRegion {
    Lang,
    Use,
    Copy,
    Close,
    Text,
    Background,
}

pub fn hit_test_targets(
    targets: &HitTargets,
    status: NativeOverlayStatus,
    read_only: bool,
    x: f32,
    y: f32,
) -> HitRegion {
    if targets.close_rect.map(|r| r.contains(x, y)).unwrap_or(false) {
        return HitRegion::Close;
    }
    if read_only && targets.copy_rect.map(|r| r.contains(x, y)).unwrap_or(false) {
        return HitRegion::Copy;
    }
    if !read_only && targets.use_rect.map(|r| r.contains(x, y)).unwrap_or(false) {
        return HitRegion::Use;
    }
    if targets.lang_rect.map(|r| r.contains(x, y)).unwrap_or(false) {
        return HitRegion::Lang;
    }
    if !read_only
        && status == NativeOverlayStatus::Ready
        && targets.text_rect.map(|r| r.contains(x, y)).unwrap_or(false)
    {
        return HitRegion::Text;
    }
    HitRegion::Background
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn to_utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn with_alpha(mut c: D2D1_COLOR_F, factor: f32) -> D2D1_COLOR_F {
    c.a = (c.a * factor).clamp(0.0, 1.0);
    c
}

pub struct NativeOverlayHost {
    pending_state: Arc<Mutex<Option<OverlayRenderState>>>,
    hwnd: Arc<AtomicIsize>,
}

impl NativeOverlayHost {
    pub fn new() -> Self {
        Self {
            pending_state: Arc::new(Mutex::new(None)),
            hwnd: Arc::new(AtomicIsize::new(0)),
        }
    }

    pub fn start(&self, action_tx: Sender<OverlayAction>) -> Result<()> {
        if self.hwnd.load(Ordering::Acquire) != 0 {
            return Ok(());
        }
        let pending = Arc::clone(&self.pending_state);
        let hwnd_slot = Arc::clone(&self.hwnd);
        let (ready_tx, ready_rx) = std_mpsc::sync_channel::<Result<isize>>(1);

        thread::Builder::new()
            .name("echotype-native-overlay".to_string())
            .spawn(move || unsafe {
                run_overlay_thread(pending, hwnd_slot, action_tx, ready_tx);
            })
            .context("Failed to spawn native overlay thread")?;

        let created = ready_rx
            .recv()
            .map_err(|_| anyhow!("Native overlay thread exited prematurely"))??;
        self.hwnd.store(created, Ordering::Release);
        Ok(())
    }

    pub fn render(&self, state: OverlayRenderState) -> Result<()> {
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw == 0 {
            return Ok(());
        }
        if let Ok(mut guard) = self.pending_state.lock() {
            *guard = Some(state);
        }
        unsafe {
            let _ = PostMessageW(
                HWND(raw as *mut c_void),
                WM_APP_UPDATE,
                WPARAM(0),
                LPARAM(0),
            );
        }
        Ok(())
    }

    pub fn hide(&self, fade: bool) -> Result<()> {
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw == 0 {
            return Ok(());
        }
        if let Ok(mut guard) = self.pending_state.lock() {
            *guard = None;
        }
        let msg = if fade { WM_APP_FADE_HIDE } else { WM_APP_HIDE };
        unsafe {
            let _ = PostMessageW(HWND(raw as *mut c_void), msg, WPARAM(0), LPARAM(0));
        }
        Ok(())
    }
}

struct WindowState {
    pending_state: Arc<Mutex<Option<OverlayRenderState>>>,
    action_tx: Sender<OverlayAction>,
    _d2d_factory: ID2D1Factory,
    dwrite_factory: IDWriteFactory,
    render_target: ID2D1DCRenderTarget,
    current_state: Option<OverlayRenderState>,
    visible: bool,
    hovered: bool,
    tracking_leave: bool,
    pressing: bool,
    dragging: bool,
    drag_start_cursor: (i32, i32),
    drag_start_win: (i32, i32),
    scale: f32,
    pad_px: i32,
    hits: HitTargets,
    breathe_start: Instant,
    timer_active: bool,
    fading_out: bool,
    fade_alpha: f32,
    scroll_y: f32,
    max_scroll_y: f32,
    user_scrolled: bool,
    last_read_only: bool,
    copied_until: Option<Instant>,
    cursor_arrow: HCURSOR,
    cursor_hand: HCURSOR,
    cursor_sizeall: HCURSOR,
}

unsafe fn run_overlay_thread(
    pending_state: Arc<Mutex<Option<OverlayRenderState>>>,
    hwnd_slot: Arc<AtomicIsize>,
    action_tx: Sender<OverlayAction>,
    ready_tx: std_mpsc::SyncSender<Result<isize>>,
) {
    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

    let init_res: Result<(HWND, Box<WindowState>)> = (|| {
        let d2d_factory: ID2D1Factory =
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                .map_err(|e| anyhow!("D2D1CreateFactory failed: {}", e))?;
        let dwrite_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
            .map_err(|e| anyhow!("DWriteCreateFactory failed: {}", e))?;

        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let render_target = d2d_factory
            .CreateDCRenderTarget(&rt_props)
            .map_err(|e| anyhow!("CreateDCRenderTarget failed: {}", e))?;

        let hinstance = GetModuleHandleW(None)
            .map(|h| windows::Win32::Foundation::HINSTANCE(h.0))
            .unwrap_or_default();

        let class_name = w!("EchoTypeNativeOverlay");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class_name,
            w!("EchoType Overlay"),
            WS_POPUP,
            0,
            0,
            260,
            40,
            None,
            None,
            hinstance,
            None,
        )
        .map_err(|e| anyhow!("CreateWindowExW failed: {}", e))?;

        let cursor_arrow = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let cursor_hand = LoadCursorW(None, IDC_HAND).unwrap_or_default();
        let cursor_sizeall = LoadCursorW(None, IDC_SIZEALL).unwrap_or_default();

        let state = Box::new(WindowState {
            pending_state,
            action_tx,
            _d2d_factory: d2d_factory,
            dwrite_factory,
            render_target,
            current_state: None,
            visible: false,
            hovered: false,
            tracking_leave: false,
            pressing: false,
            dragging: false,
            drag_start_cursor: (0, 0),
            drag_start_win: (0, 0),
            scale: 1.0,
            pad_px: 4,
            hits: HitTargets::default(),
            breathe_start: Instant::now(),
            timer_active: false,
            fading_out: false,
            fade_alpha: 1.0,
            scroll_y: 0.0,
            max_scroll_y: 0.0,
            user_scrolled: false,
            last_read_only: false,
            copied_until: None,
            cursor_arrow,
            cursor_hand,
            cursor_sizeall,
        });
        Ok((hwnd, state))
    })();

    let (hwnd, state_box) = match init_res {
        Ok(pair) => pair,
        Err(e) => {
            let _ = ready_tx.send(Err(e));
            CoUninitialize();
            return;
        }
    };

    SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state_box) as isize);
    let raw_hwnd = hwnd.0 as isize;
    OVERLAY_HWND.store(raw_hwnd, Ordering::Release);
    hwnd_slot.store(raw_hwnd, Ordering::Release);
    let _ = ready_tx.send(Ok(raw_hwnd));

    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }

    CoUninitialize();
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let st = &mut *ptr;

    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_APP_UPDATE => {
            let next = st.pending_state.lock().ok().and_then(|mut g| g.take());
            if let Some(next_state) = next {
                if st.fading_out {
                    let _ = KillTimer(hwnd, TIMER_FADEOUT);
                    st.fading_out = false;
                }
                st.fade_alpha = 1.0;
                let prev_status = st.current_state.as_ref().map(|s| s.status);
                if !st.visible || next_state.read_only != st.last_read_only {
                    st.hovered = false;
                    st.tracking_leave = false;
                    st.pressing = false;
                    st.dragging = false;
                    st.user_scrolled = false;
                    st.scroll_y = 0.0;
                    st.copied_until = None;
                } else if next_state.status == NativeOverlayStatus::Translating
                    && prev_status != Some(NativeOverlayStatus::Translating)
                {
                    st.user_scrolled = false;
                    st.copied_until = None;
                }
                st.last_read_only = next_state.read_only;
                let is_loading = next_state.status == NativeOverlayStatus::Translating;
                if is_loading && !st.timer_active {
                    st.breathe_start = Instant::now();
                    SetTimer(hwnd, TIMER_BREATHE, 33, None);
                    st.timer_active = true;
                } else if !is_loading && st.timer_active {
                    let _ = KillTimer(hwnd, TIMER_BREATHE);
                    st.timer_active = false;
                }
                st.current_state = Some(next_state);
                render_current_frame(hwnd, st);
            }
            LRESULT(0)
        }
        WM_APP_HIDE => {
            if st.timer_active {
                let _ = KillTimer(hwnd, TIMER_BREATHE);
                st.timer_active = false;
            }
            if st.fading_out {
                let _ = KillTimer(hwnd, TIMER_FADEOUT);
                st.fading_out = false;
            }
            let _ = KillTimer(hwnd, TIMER_COPIED);
            st.fade_alpha = 1.0;
            st.current_state = None;
            st.visible = false;
            st.hovered = false;
            st.tracking_leave = false;
            st.user_scrolled = false;
            st.scroll_y = 0.0;
            st.max_scroll_y = 0.0;
            st.copied_until = None;
            if st.pressing {
                let _ = ReleaseCapture();
                st.pressing = false;
            }
            st.dragging = false;
            let _ = ShowWindow(hwnd, SW_HIDE);
            LRESULT(0)
        }
        WM_APP_FADE_HIDE => {
            if !st.visible || st.current_state.is_none() {
                st.fading_out = false;
                st.fade_alpha = 1.0;
                let _ = ShowWindow(hwnd, SW_HIDE);
            } else if !st.fading_out {
                st.fading_out = true;
                st.fade_alpha = 1.0;
                SetTimer(hwnd, TIMER_FADEOUT, 20, None);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_BREATHE && st.visible {
                render_current_frame(hwnd, st);
            } else if wparam.0 == TIMER_COPIED {
                let _ = KillTimer(hwnd, TIMER_COPIED);
                st.copied_until = None;
                if st.visible {
                    render_current_frame(hwnd, st);
                }
            } else if wparam.0 == TIMER_FADEOUT {
                if st.fading_out && st.visible {
                    st.fade_alpha = (st.fade_alpha - 0.085).max(0.0);
                    if st.fade_alpha <= 0.01 {
                        let _ = KillTimer(hwnd, TIMER_FADEOUT);
                        if st.timer_active {
                            let _ = KillTimer(hwnd, TIMER_BREATHE);
                            st.timer_active = false;
                        }
                        st.fading_out = false;
                        st.fade_alpha = 1.0;
                        st.current_state = None;
                        st.visible = false;
                        st.hovered = false;
                        st.tracking_leave = false;
                        st.user_scrolled = false;
                        st.scroll_y = 0.0;
                        st.max_scroll_y = 0.0;
                        st.copied_until = None;
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    } else {
                        render_current_frame(hwnd, st);
                    }
                } else {
                    let _ = KillTimer(hwnd, TIMER_FADEOUT);
                    st.fading_out = false;
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            if st.visible && st.max_scroll_y > 0.5 {
                let wheel_delta = ((wparam.0 >> 16) as i16) as f32 / 120.0;
                st.scroll_y = (st.scroll_y - wheel_delta * 36.0).clamp(0.0, st.max_scroll_y);
                st.user_scrolled = true;
                render_current_frame(hwnd, st);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if !st.tracking_leave {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                if TrackMouseEvent(&mut tme).is_ok() {
                    st.tracking_leave = true;
                }
            }
            if !st.hovered {
                st.hovered = true;
                render_current_frame(hwnd, st);
            }
            if st.pressing {
                let mut cur = POINT::default();
                if GetCursorPos(&mut cur).is_ok() {
                    let dx = cur.x - st.drag_start_cursor.0;
                    let dy = cur.y - st.drag_start_cursor.1;
                    if !st.dragging && (dx.abs() >= 4 || dy.abs() >= 4) {
                        st.dragging = true;
                        SetCursor(st.cursor_sizeall);
                    }
                    if st.dragging {
                        let new_win_x = st.drag_start_win.0 + dx;
                        let new_win_y = st.drag_start_win.1 + dy;
                        let _ = SetWindowPos(
                            hwnd,
                            HWND_TOPMOST,
                            new_win_x,
                            new_win_y,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            st.tracking_leave = false;
            if st.hovered {
                st.hovered = false;
                if st.visible {
                    render_current_frame(hwnd, st);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            SetCapture(hwnd);
            st.pressing = true;
            st.dragging = false;
            let mut cur = POINT::default();
            let _ = GetCursorPos(&mut cur);
            st.drag_start_cursor = (cur.x, cur.y);
            let mut rc = RECT::default();
            let _ = GetWindowRect(hwnd, &mut rc);
            st.drag_start_win = (rc.left, rc.top);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let was_pressing = st.pressing;
            let was_dragging = st.dragging;
            st.pressing = false;
            st.dragging = false;
            if was_pressing {
                let _ = ReleaseCapture();
            }
            if was_dragging {
                let mut rc = RECT::default();
                if GetWindowRect(hwnd, &mut rc).is_ok() {
                    let card_x = rc.left + st.pad_px;
                    let card_y = rc.top + st.pad_px;
                    if let Some(ref mut cur_state) = st.current_state {
                        cur_state.placement = OverlayPlacement::Pinned(card_x, card_y, cur_state.placement.anchor());
                    }
                    let _ = st.action_tx.try_send(OverlayAction::PinnedAt(card_x, card_y));
                }
            } else if was_pressing {
                let client_x = (lparam.0 & 0xFFFF) as i16 as f32;
                let client_y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let dip_x = client_x / st.scale.max(1.0);
                let dip_y = client_y / st.scale.max(1.0);
                if let Some(ref cur_state) = st.current_state {
                    match hit_test_targets(
                        &st.hits,
                        cur_state.status,
                        cur_state.read_only,
                        dip_x,
                        dip_y,
                    ) {
                        HitRegion::Close => {
                            let _ = st.action_tx.try_send(OverlayAction::Dismiss);
                        }
                        HitRegion::Lang => {
                            let _ = st.action_tx.try_send(OverlayAction::CycleTargetLang);
                        }
                        HitRegion::Copy => {
                            st.copied_until =
                                Some(Instant::now() + Duration::from_millis(1200));
                            SetTimer(hwnd, TIMER_COPIED, 1250, None);
                            let _ = st.action_tx.try_send(OverlayAction::Copy);
                            render_current_frame(hwnd, st);
                        }
                        HitRegion::Use | HitRegion::Text => {
                            let _ = st.action_tx.try_send(OverlayAction::Accept);
                        }
                        HitRegion::Background => {}
                    }
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => LRESULT(0),
        WM_RBUTTONUP => {
            if st.visible {
                show_overlay_context_menu(hwnd, st);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if st.dragging {
                SetCursor(st.cursor_sizeall);
                return LRESULT(1);
            }
            let mut cur = POINT::default();
            let mut rc = RECT::default();
            if GetCursorPos(&mut cur).is_ok() && GetWindowRect(hwnd, &mut rc).is_ok() {
                let dip_x = ((cur.x - rc.left) as f32) / st.scale.max(1.0);
                let dip_y = ((cur.y - rc.top) as f32) / st.scale.max(1.0);
                if let Some(ref cur_state) = st.current_state {
                    let region = hit_test_targets(
                        &st.hits,
                        cur_state.status,
                        cur_state.read_only,
                        dip_x,
                        dip_y,
                    );
                    let cursor = if region == HitRegion::Background {
                        st.cursor_arrow
                    } else {
                        st.cursor_hand
                    };
                    SetCursor(cursor);
                    return LRESULT(1);
                }
            }
            SetCursor(st.cursor_arrow);
            LRESULT(1)
        }
        WM_NCDESTROY => {
            OVERLAY_HWND.store(0, Ordering::Release);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr));
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn render_current_frame(hwnd: HWND, st: &mut WindowState) {
    let Some(state) = st.current_state.clone() else {
        return;
    };
    let trimmed = state.text.trim();
    if trimmed.is_empty() && state.status == NativeOverlayStatus::Ready {
        return;
    }

    let resolved_placement = match state.placement {
        OverlayPlacement::Anchor(anchor_opt) => OverlayPlacement::Anchor(Some(
            anchor_opt
                .or_else(|| foreground_window_rect())
                .unwrap_or(ScreenRect {
                    x: 400,
                    y: 400,
                    width: 440,
                    height: 40,
                }),
        )),
        pinned @ OverlayPlacement::Pinned(..) => pinned,
    };

    let monitor_pt = match resolved_placement {
        OverlayPlacement::Anchor(Some(a)) => POINT {
            x: a.x + a.width / 2,
            y: a.y + a.height / 2,
        },
        OverlayPlacement::Anchor(None) => POINT { x: 400, y: 400 },
        OverlayPlacement::Pinned(px, py, _) => POINT { x: px, y: py },
    };

    let hmon = MonitorFromPoint(monitor_pt, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let work = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
        mi.rcWork
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        }
    };
    let work_rect = ScreenRect {
        x: work.left,
        y: work.top,
        width: work.right - work.left,
        height: work.bottom - work.top,
    };

    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
    let scale = ((dpi_x as f32) / 96.0).max(1.0);
    st.scale = scale;
    let pad_px = (SHADOW_PAD * scale).round() as i32;
    st.pad_px = pad_px;

    let palette = overlay_theme_palette(state.theme);
    let font_size = (state.font_size.clamp(11, 20)) as f32;
    let line_height = (font_size * 1.45).max(19.0);
    let max_lines = if state.read_only {
        state.max_lines.max(8)
    } else {
        state.max_lines.clamp(1, 5)
    };
    let input_width = if state.read_only {
        None
    } else {
        state.placement.anchor().map(|anchor| anchor.width)
    };
    let font_name_w = to_wide(resolve_windows_font_name(&state.font_family));
    let locale_w = to_wide("zh-CN");

    let Ok(text_format) = st.dwrite_factory.CreateTextFormat(
        PCWSTR(font_name_w.as_ptr()),
        None,
        DWRITE_FONT_WEIGHT_NORMAL,
        DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_STRETCH_NORMAL,
        font_size,
        PCWSTR(locale_w.as_ptr()),
    ) else {
        return;
    };

    let display_text = if trimmed.is_empty() {
        match state.status {
            NativeOverlayStatus::Error => "翻译失败".to_string(),
            NativeOverlayStatus::Translating => "正在翻译…".to_string(),
            NativeOverlayStatus::Ready => String::new(),
        }
    } else {
        trimmed.to_string()
    };
    let display_utf16 = to_utf16(&display_text);

    // Measure natural single-line width first
    let _ = text_format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
    let Ok(measure_layout) = st
        .dwrite_factory
        .CreateTextLayout(&display_utf16, &text_format, 4096.0, 200.0)
    else {
        return;
    };
    let mut single_metrics = DWRITE_TEXT_METRICS::default();
    let _ = measure_layout.GetMetrics(&mut single_metrics);

    let is_ready = state.status == NativeOverlayStatus::Ready;
    let is_translating = state.status == NativeOverlayStatus::Translating;
    let lang_text = lang_short_label(&state.target_lang);
    let lang_utf16 = to_utf16(&lang_text);
    let lang_format = st
        .dwrite_factory
        .CreateTextFormat(
            PCWSTR(to_wide("Microsoft YaHei UI").as_ptr()),
            None,
            DWRITE_FONT_WEIGHT_MEDIUM,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            10.0,
            PCWSTR(locale_w.as_ptr()),
        )
        .ok();
    let lang_badge_w = if let Some(ref fmt) = lang_format {
        if let Ok(tl) = st
            .dwrite_factory
            .CreateTextLayout(&lang_utf16, fmt, 64.0, 20.0)
        {
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = tl.GetMetrics(&mut m);
            m.widthIncludingTrailingWhitespace.ceil().max(14.0)
        } else {
            18.0
        }
    } else {
        18.0
    };

    let action_btn_w: f32 = if is_ready {
        if state.read_only {
            20.0
        } else {
            34.0
        }
    } else if is_translating {
        20.0
    } else {
        0.0
    };
    let close_btn_w: f32 = 16.0;
    let right_group_w = if action_btn_w > 0.0 {
        action_btn_w + 3.0 + close_btn_w
    } else {
        close_btn_w
    };
    let grip_w: f32 = 6.0;
    let left_pad: f32 = 7.0;
    let right_pad: f32 = 7.0;
    let gap: f32 = 6.0;
    let chrome_w = left_pad + grip_w + gap + lang_badge_w + gap + gap + right_group_w + right_pad;

    let desired_logical_w = chrome_w + single_metrics.widthIncludingTrailingWhitespace.ceil() + 6.0;
    let desired_phys_w = (desired_logical_w * scale).round() as i32;

    let (_, _, card_phys_w, _) = compute_overlay_geometry(
        resolved_placement,
        desired_phys_w,
        (36.0 * scale).round() as i32,
        work_rect,
        input_width,
        scale as f64,
    );
    let card_w = (card_phys_w as f32) / scale;
    let text_avail_w = (card_w - chrome_w).max(1.0);

    let is_multiline = (state.read_only || max_lines > 1) && state.status != NativeOverlayStatus::Error;
    let _ = text_format.SetWordWrapping(if is_multiline {
        DWRITE_WORD_WRAPPING_WRAP
    } else {
        DWRITE_WORD_WRAPPING_NO_WRAP
    });

    let Ok(final_layout): Result<IDWriteTextLayout, _> = st
        .dwrite_factory
        .CreateTextLayout(&display_utf16, &text_format, text_avail_w, 8192.0)
    else {
        return;
    };
    let mut final_metrics = DWRITE_TEXT_METRICS::default();
    let _ = final_layout.GetMetrics(&mut final_metrics);

    let v_pad = if is_multiline { 6.0 } else { 4.0 };
    let visible_text_h = if is_multiline {
        let max_h = line_height * (max_lines as f32);
        final_metrics.height.clamp(line_height, max_h)
    } else {
        line_height.max(final_metrics.height.min(line_height + 2.0))
    };

    let card_h_cap = if state.read_only { 320.0 } else { 260.0 };
    let card_h = (visible_text_h + v_pad * 2.0).clamp(palette.min_height, card_h_cap);
    let card_phys_h = (card_h * scale).round() as i32;

    let (card_x, card_y, card_phys_w, card_phys_h) = compute_overlay_geometry(
        resolved_placement,
        card_phys_w,
        card_phys_h,
        work_rect,
        input_width,
        scale as f64,
    );
    let card_w = (card_phys_w as f32) / scale;
    let card_h = (card_phys_h as f32) / scale;

    let win_w_px = card_phys_w + pad_px * 2;
    let win_h_px = card_phys_h + pad_px * 2;
    let win_x = card_x - pad_px;
    let win_y = card_y - pad_px;

    let card_left = SHADOW_PAD;
    let card_top = SHADOW_PAD;
    let card_right = card_left + card_w;
    let card_bottom = card_top + card_h;

    let single_line_mode = !is_multiline || final_metrics.lineCount <= 1;
    let top_row_y = if single_line_mode {
        card_top + (card_h - 19.0) * 0.5
    } else {
        card_top + v_pad
    };

    let grip_x = card_left + left_pad;
    let lang_x = grip_x + grip_w + gap;
    let text_x = lang_x + lang_badge_w + gap;
    let close_x = card_right - right_pad - close_btn_w;
    let use_x = close_x - 3.0 - action_btn_w;
    let text_right = if action_btn_w > 0.0 {
        use_x - gap
    } else {
        close_x - gap
    };
    let text_top = if single_line_mode {
        card_top + (card_h - final_metrics.height) * 0.5 + 0.8
    } else {
        card_top + v_pad
    };
    let text_clip_top = if single_line_mode {
        card_top + 2.0
    } else {
        text_top
    };
    let text_clip_h = if single_line_mode {
        (card_h - 4.0).max(visible_text_h)
    } else {
        visible_text_h
    };
    let text_box_w = (text_right - text_x).max(1.0);

    st.hits = HitTargets {
        lang_rect: Some(DipRect {
            left: lang_x - 2.0,
            top: top_row_y - 2.0,
            right: lang_x + lang_badge_w + 4.0,
            bottom: top_row_y + 21.0,
        }),
        text_rect: Some(DipRect {
            left: text_x,
            top: text_clip_top,
            right: text_right,
            bottom: text_clip_top + text_clip_h,
        }),
        use_rect: if is_ready && !state.read_only {
            Some(DipRect {
                left: use_x,
                top: top_row_y + 1.0,
                right: use_x + action_btn_w,
                bottom: top_row_y + 18.0,
            })
        } else {
            None
        },
        copy_rect: if is_ready && state.read_only {
            Some(DipRect {
                left: use_x,
                top: top_row_y + 1.0,
                right: use_x + action_btn_w,
                bottom: top_row_y + 18.0,
            })
        } else {
            None
        },
        close_rect: Some(DipRect {
            left: close_x,
            top: top_row_y + 1.0,
            right: close_x + close_btn_w,
            bottom: top_row_y + 18.0,
        }),
    };

    // Multiline vertical scroll (wheel-scrollable; default top for read-only, tail for Echo Mode)
    let max_scroll_y = if is_multiline && final_metrics.height > visible_text_h {
        final_metrics.height - visible_text_h
    } else {
        0.0
    };
    st.max_scroll_y = max_scroll_y;
    let scroll_y = if max_scroll_y <= 0.5 {
        st.scroll_y = 0.0;
        0.0
    } else if st.user_scrolled {
        st.scroll_y = st.scroll_y.clamp(0.0, max_scroll_y);
        st.scroll_y
    } else if state.read_only {
        st.scroll_y = 0.0;
        0.0
    } else {
        st.scroll_y = max_scroll_y;
        max_scroll_y
    };
    let scroll_x = if !is_multiline && final_metrics.widthIncludingTrailingWhitespace > text_box_w {
        final_metrics.widthIncludingTrailingWhitespace - text_box_w
    } else {
        0.0
    };

    // Create 32-bit premultiplied BGRA DIB surface
    let mem_dc: HDC = CreateCompatibleDC(None);
    if mem_dc.0.is_null() {
        return;
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: win_w_px,
            biHeight: -win_h_px,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits_ptr: *mut c_void = std::ptr::null_mut();
    let Ok(dib): Result<HBITMAP, _> = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) else {
        let _ = DeleteDC(mem_dc);
        return;
    };
    let old_bmp = SelectObject(mem_dc, dib);

    let bind_rc = RECT {
        left: 0,
        top: 0,
        right: win_w_px,
        bottom: win_h_px,
    };
    st.render_target.SetDpi(96.0 * scale, 96.0 * scale);
    if st.render_target.BindDC(mem_dc, &bind_rc).is_ok() {
        st.render_target.BeginDraw();
        let transparent = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        };
        st.render_target.Clear(Some(&transparent));

        // 1. Subtle flat outer drop shadow
        for (expand, alpha) in [(2.5f32, 0.08f32), (1.0f32, 0.14f32)] {
            if let Ok(sh_brush) = st.render_target.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: alpha,
                },
                None,
            ) {
                let sh_rect = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: card_left - expand * 0.5,
                        top: card_top + 1.0,
                        right: card_right + expand * 0.5,
                        bottom: card_bottom + expand,
                    },
                    radiusX: palette.radius + expand * 0.5,
                    radiusY: palette.radius + expand * 0.5,
                };
                st.render_target.FillRoundedRectangle(&sh_rect, &sh_brush);
            }
        }

        // 2. Card fill + 1px flat border
        let card_rrect = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: card_left,
                top: card_top,
                right: card_right,
                bottom: card_bottom,
            },
            radiusX: palette.radius,
            radiusY: palette.radius,
        };
        if let Ok(bg_brush) = st.render_target.CreateSolidColorBrush(&palette.shell_bg, None) {
            st.render_target.FillRoundedRectangle(&card_rrect, &bg_brush);
        }
        if let Ok(border_brush) = st
            .render_target
            .CreateSolidColorBrush(&palette.shell_border, None)
        {
            st.render_target
                .DrawRoundedRectangle(&card_rrect, &border_brush, 1.0, None);
        }

        // 3. Left 6-dot drag grip
        let grip_alpha = if st.hovered { 0.65 } else { 0.30 };
        if let Ok(grip_brush) = st
            .render_target
            .CreateSolidColorBrush(&with_alpha(palette.muted_color, grip_alpha), None)
        {
            let grip_top = top_row_y + 5.0;
            for row in 0..3 {
                for col in 0..2 {
                    let dot = D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: grip_x + 1.5 + (col as f32) * 3.0,
                            y: grip_top + (row as f32) * 3.5,
                        },
                        radiusX: 0.95,
                        radiusY: 0.95,
                    };
                    st.render_target.FillEllipse(&dot, &grip_brush);
                }
            }
        }

        // 4. Language badge + breathing dot (zero layout shift)
        let badge_alpha = if st.hovered { 0.95 } else { 0.72 };
        if let Some(ref fmt) = lang_format {
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            if let Ok(tl) = st
                .dwrite_factory
                .CreateTextLayout(&lang_utf16, fmt, lang_badge_w + 4.0, 19.0)
            {
                if let Ok(badge_brush) = st
                    .render_target
                    .CreateSolidColorBrush(&with_alpha(palette.muted_color, badge_alpha), None)
                {
                    st.render_target.DrawTextLayout(
                        D2D_POINT_2F {
                            x: lang_x,
                            y: top_row_y,
                        },
                        &tl,
                        &badge_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    );
                }
            }
        }

        if state.status == NativeOverlayStatus::Translating {
            let elapsed = st.breathe_start.elapsed().as_secs_f32();
            let pulse = 0.625 + 0.375 * (elapsed * 4.5).sin();
            if let Ok(dot_brush) = st
                .render_target
                .CreateSolidColorBrush(&with_alpha(palette.loading_accent, pulse), None)
            {
                let dot = D2D1_ELLIPSE {
                    point: D2D_POINT_2F {
                        x: lang_x + lang_badge_w + 2.5,
                        y: top_row_y + 4.0,
                    },
                    radiusX: 2.5,
                    radiusY: 2.5,
                };
                st.render_target.FillEllipse(&dot, &dot_brush);
            }
        }

        // 5. Clipped text viewport with tail-first scroll
        let clip_rect = D2D_RECT_F {
            left: text_x,
            top: text_clip_top,
            right: text_x + text_box_w,
            bottom: text_clip_top + text_clip_h,
        };
        let text_color = if state.status == NativeOverlayStatus::Error {
            ERROR_COLOR
        } else if state.status == NativeOverlayStatus::Translating {
            with_alpha(palette.text_color, 0.72)
        } else {
            palette.text_color
        };
        if let Ok(text_brush) = st.render_target.CreateSolidColorBrush(&text_color, None) {
            st.render_target
                .PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            st.render_target.DrawTextLayout(
                D2D_POINT_2F {
                    x: text_x - scroll_x,
                    y: text_top - scroll_y,
                },
                &final_layout,
                &text_brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
            st.render_target.PopAxisAlignedClip();
        }

        if max_scroll_y > 1.0 && text_clip_h > 16.0 {
            let total_h = final_metrics.height.max(text_clip_h + 1.0);
            let thumb_h = ((text_clip_h / total_h) * text_clip_h).clamp(16.0, text_clip_h);
            let thumb_y = text_clip_top + (scroll_y / max_scroll_y) * (text_clip_h - thumb_h);
            let sb_alpha = if st.hovered { 0.45 } else { 0.25 };
            if let Ok(sb_brush) = st
                .render_target
                .CreateSolidColorBrush(&with_alpha(palette.muted_color, sb_alpha), None)
            {
                st.render_target.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: text_right + 1.5,
                            top: thumb_y,
                            right: text_right + 4.0,
                            bottom: thumb_y + thumb_h,
                        },
                        radiusX: 1.25,
                        radiusY: 1.25,
                    },
                    &sb_brush,
                );
            }
        }

        // 6. Right action buttons (loading spinner, "使用", Copy icon + "×")
        let ctrl_alpha = if st.hovered { 1.0 } else { 0.65 };
        if is_translating {
            let loading_rect = DipRect {
                left: use_x,
                top: top_row_y + 1.0,
                right: use_x + action_btn_w,
                bottom: top_row_y + 18.0,
            };
            if let Ok(btn_bg_brush) = st
                .render_target
                .CreateSolidColorBrush(&with_alpha(palette.btn_bg, ctrl_alpha), None)
            {
                st.render_target.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: loading_rect.to_d2d(),
                        radiusX: 4.0,
                        radiusY: 4.0,
                    },
                    &btn_bg_brush,
                );
            }
            let cx = (loading_rect.left + loading_rect.right) * 0.5;
            let cy = (loading_rect.top + loading_rect.bottom) * 0.5;
            let r = 4.3_f32;
            if let Ok(track_brush) = st
                .render_target
                .CreateSolidColorBrush(&with_alpha(palette.muted_color, 0.28), None)
            {
                let ring = D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: r,
                    radiusY: r,
                };
                st.render_target.DrawEllipse(&ring, &track_brush, 1.3, None);
            }
            if let Ok(spin_brush) = st
                .render_target
                .CreateSolidColorBrush(&with_alpha(palette.loading_accent, 0.95), None)
            {
                let theta0 = st.breathe_start.elapsed().as_secs_f32() * 6.5;
                let arc_rad = std::f32::consts::PI * (220.0 / 180.0);
                let steps = 12usize;
                for i in 0..steps {
                    let a0 = theta0 + arc_rad * (i as f32 / steps as f32);
                    let a1 = theta0 + arc_rad * ((i + 1) as f32 / steps as f32);
                    st.render_target.DrawLine(
                        D2D_POINT_2F {
                            x: cx + r * a0.cos(),
                            y: cy + r * a0.sin(),
                        },
                        D2D_POINT_2F {
                            x: cx + r * a1.cos(),
                            y: cy + r * a1.sin(),
                        },
                        &spin_brush,
                        1.5,
                        None,
                    );
                }
            }
        }
        if let Some(copy_rect) = st.hits.copy_rect {
            let is_copied = st.copied_until.is_some_and(|until| Instant::now() < until);
            if let Ok(btn_bg_brush) = st
                .render_target
                .CreateSolidColorBrush(&with_alpha(palette.btn_bg, ctrl_alpha), None)
            {
                st.render_target.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: copy_rect.to_d2d(),
                        radiusX: 4.0,
                        radiusY: 4.0,
                    },
                    &btn_bg_brush,
                );
            }
            let icon_color = if is_copied {
                with_alpha(palette.loading_accent, 1.0)
            } else {
                with_alpha(palette.btn_text, ctrl_alpha)
            };
            if let Ok(icon_brush) = st.render_target.CreateSolidColorBrush(&icon_color, None) {
                let cx = (copy_rect.left + copy_rect.right) * 0.5;
                let cy = (copy_rect.top + copy_rect.bottom) * 0.5;
                if is_copied {
                    st.render_target.DrawLine(
                        D2D_POINT_2F { x: cx - 3.5, y: cy + 0.3 },
                        D2D_POINT_2F { x: cx - 1.0, y: cy + 2.8 },
                        &icon_brush,
                        1.4,
                        None,
                    );
                    st.render_target.DrawLine(
                        D2D_POINT_2F { x: cx - 1.0, y: cy + 2.8 },
                        D2D_POINT_2F { x: cx + 3.8, y: cy - 2.6 },
                        &icon_brush,
                        1.4,
                        None,
                    );
                } else {
                    // Back card top/left L-outline + front rounded rect
                    st.render_target.DrawLine(
                        D2D_POINT_2F { x: cx - 3.6, y: cy + 1.8 },
                        D2D_POINT_2F { x: cx - 3.6, y: cy - 3.8 },
                        &icon_brush,
                        1.1,
                        None,
                    );
                    st.render_target.DrawLine(
                        D2D_POINT_2F { x: cx - 3.6, y: cy - 3.8 },
                        D2D_POINT_2F { x: cx + 1.4, y: cy - 3.8 },
                        &icon_brush,
                        1.1,
                        None,
                    );
                    st.render_target.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: cx - 1.4,
                                top: cy - 1.6,
                                right: cx + 3.6,
                                bottom: cy + 4.0,
                            },
                            radiusX: 1.0,
                            radiusY: 1.0,
                        },
                        &icon_brush,
                        1.1,
                        None,
                    );
                }
            }
        }
        if let Some(use_rect) = st.hits.use_rect {
            if let Ok(btn_bg_brush) = st
                .render_target
                .CreateSolidColorBrush(&with_alpha(palette.btn_bg, ctrl_alpha), None)
            {
                st.render_target.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: use_rect.to_d2d(),
                        radiusX: 4.0,
                        radiusY: 4.0,
                    },
                    &btn_bg_brush,
                );
            }
            if let Ok(btn_fmt) = st.dwrite_factory.CreateTextFormat(
                PCWSTR(to_wide("Microsoft YaHei UI").as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                10.0,
                PCWSTR(locale_w.as_ptr()),
            ) {
                let _ = btn_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = btn_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let use_utf16 = to_utf16("使用");
                if let Ok(use_tl) = st.dwrite_factory.CreateTextLayout(
                    &use_utf16,
                    &btn_fmt,
                    use_rect.right - use_rect.left,
                    use_rect.bottom - use_rect.top,
                ) {
                    if let Ok(btn_txt_brush) = st
                        .render_target
                        .CreateSolidColorBrush(&with_alpha(palette.btn_text, ctrl_alpha), None)
                    {
                        st.render_target.DrawTextLayout(
                            D2D_POINT_2F {
                                x: use_rect.left,
                                y: use_rect.top,
                            },
                            &use_tl,
                            &btn_txt_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        );
                    }
                }
            }
        }

        if let Some(close_rect) = st.hits.close_rect {
            if let Ok(close_fmt) = st.dwrite_factory.CreateTextFormat(
                PCWSTR(to_wide("Segoe UI").as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                12.0,
                PCWSTR(locale_w.as_ptr()),
            ) {
                let _ = close_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = close_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let x_utf16 = to_utf16("×");
                if let Ok(close_tl) = st.dwrite_factory.CreateTextLayout(
                    &x_utf16,
                    &close_fmt,
                    close_rect.right - close_rect.left,
                    close_rect.bottom - close_rect.top,
                ) {
                    if let Ok(close_brush) = st
                        .render_target
                        .CreateSolidColorBrush(&with_alpha(palette.muted_color, ctrl_alpha), None)
                    {
                        st.render_target.DrawTextLayout(
                            D2D_POINT_2F {
                                x: close_rect.left,
                                y: close_rect.top - 0.5,
                            },
                            &close_tl,
                            &close_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        );
                    }
                }
            }
        }

        let _ = st.render_target.EndDraw(None, None);

        let base_alpha = if st.hovered && !st.fading_out {
            255.0f32
        } else {
            ((state.opacity.clamp(25, 100) as f32) / 100.0) * 255.0
        };
        let master_alpha = (base_alpha * st.fade_alpha.clamp(0.0, 1.0)).round() as u8;
        let pt_dst = POINT {
            x: win_x,
            y: win_y,
        };
        let sz = SIZE {
            cx: win_w_px,
            cy: win_h_px,
        };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: master_alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = UpdateLayeredWindow(
            hwnd,
            None,
            Some(&pt_dst),
            Some(&sz),
            mem_dc,
            Some(&pt_src),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );

        if !st.visible {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            st.visible = true;
        }
    }

    SelectObject(mem_dc, old_bmp);
    let _ = DeleteObject(dib);
    let _ = DeleteDC(mem_dc);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palettes_cover_all_eight_themes() {
        let all = [
            UiTheme::NativeLight,
            UiTheme::WarmPaper,
            UiTheme::RoseDawn,
            UiTheme::MatchaLight,
            UiTheme::Dracula,
            UiTheme::Ghost,
            UiTheme::MidnightInk,
            UiTheme::GruvboxDark,
        ];
        for t in all {
            let p = overlay_theme_palette(t);
            assert!(p.min_height >= 30.0);
            assert!(p.radius >= 6.0);
            assert!(p.shell_bg.a > 0.5);
        }
    }

    #[test]
    fn font_and_lang_short_mapping_match_frontend() {
        assert_eq!(resolve_windows_font_name("system"), "Microsoft YaHei UI");
        assert_eq!(resolve_windows_font_name("mono"), "Cascadia Mono");
        assert_eq!(resolve_windows_font_name("serif"), "KaiTi");
        assert_eq!(resolve_windows_font_name("pingfang"), "DengXian");
        assert_eq!(lang_short_label("zh-cn"), "中");
        assert_eq!(lang_short_label("en"), "EN");
        assert_eq!(lang_short_label("ja"), "JA");
    }

    #[test]
    fn hit_test_prioritizes_controls_and_only_accepts_ready_text() {
        let targets = HitTargets {
            lang_rect: Some(DipRect {
                left: 10.0,
                top: 4.0,
                right: 32.0,
                bottom: 24.0,
            }),
            text_rect: Some(DipRect {
                left: 38.0,
                top: 4.0,
                right: 200.0,
                bottom: 24.0,
            }),
            use_rect: Some(DipRect {
                left: 206.0,
                top: 4.0,
                right: 240.0,
                bottom: 22.0,
            }),
            copy_rect: Some(DipRect {
                left: 220.0,
                top: 4.0,
                right: 240.0,
                bottom: 22.0,
            }),
            close_rect: Some(DipRect {
                left: 243.0,
                top: 4.0,
                right: 259.0,
                bottom: 22.0,
            }),
        };
        assert_eq!(
            hit_test_targets(&targets, NativeOverlayStatus::Ready, false, 250.0, 12.0),
            HitRegion::Close
        );
        assert_eq!(
            hit_test_targets(&targets, NativeOverlayStatus::Ready, false, 220.0, 12.0),
            HitRegion::Use
        );
        assert_eq!(
            hit_test_targets(&targets, NativeOverlayStatus::Ready, false, 18.0, 12.0),
            HitRegion::Lang
        );
        assert_eq!(
            hit_test_targets(&targets, NativeOverlayStatus::Ready, false, 100.0, 12.0),
            HitRegion::Text
        );
        assert_eq!(
            hit_test_targets(&targets, NativeOverlayStatus::Translating, false, 100.0, 12.0),
            HitRegion::Background
        );
        // Read-only selection overlay prioritizes Copy icon and blocks Text click acceptance
        assert_eq!(
            hit_test_targets(&targets, NativeOverlayStatus::Ready, true, 230.0, 12.0),
            HitRegion::Copy
        );
        assert_eq!(
            hit_test_targets(&targets, NativeOverlayStatus::Ready, true, 100.0, 12.0),
            HitRegion::Background
        );
    }
}
