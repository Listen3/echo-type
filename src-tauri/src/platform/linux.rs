use anyhow::{anyhow, Result};
use tokio::sync::mpsc::Sender;

use crate::platform::{
    FocusedInputContext, InputSignal, OverlayAction, OverlayRenderState, PermissionStatus,
    PlatformBridge,
};

pub struct LinuxBridge;

impl LinuxBridge {
    pub fn new() -> Self {
        Self
    }
}

impl PlatformBridge for LinuxBridge {
    fn get_focused_context(&self) -> Result<Option<FocusedInputContext>> {
        Ok(None)
    }

    fn start_watcher(&self, _tx: Sender<InputSignal>) -> Result<()> {
        Err(anyhow!("Linux AT-SPI2 / X11 adapter planned for Phase 4"))
    }

    fn start_overlay_host(&self, _action_tx: Sender<OverlayAction>) -> Result<()> {
        Ok(())
    }

    fn replace_text(&self, _translated: &str) -> Result<()> {
        Err(anyhow!("Linux replace_text planned for Phase 4"))
    }

    fn capture_via_clipboard(&self) -> Result<Option<FocusedInputContext>> {
        Ok(None)
    }

    fn render_overlay(&self, _state: OverlayRenderState) -> Result<()> {
        Ok(())
    }

    fn hide_native_overlay(&self, _fade: bool) -> Result<()> {
        Ok(())
    }

    fn check_permissions(&self) -> PermissionStatus {
        PermissionStatus {
            input_monitoring_granted: None,
            accessibility_granted: false,
            message: Some("Linux AT-SPI2 / X11 实验性适配将在 Phase 4 提供".to_string()),
        }
    }
}
