use anyhow::{anyhow, Result};
use tokio::sync::mpsc::Sender;

use crate::platform::{
    FocusedInputContext, InputSignal, OverlayAction, OverlayRenderState, PermissionStatus,
    PlatformBridge,
};

pub struct MacosBridge;

impl MacosBridge {
    pub fn new() -> Self {
        Self
    }
}

impl PlatformBridge for MacosBridge {
    fn get_focused_context(&self) -> Result<Option<FocusedInputContext>> {
        Ok(None)
    }

    fn start_watcher(&self, _tx: Sender<InputSignal>) -> Result<()> {
        Err(anyhow!("macOS AXUIElement adapter planned for Phase 3"))
    }

    fn start_overlay_host(&self, _action_tx: Sender<OverlayAction>) -> Result<()> {
        Ok(())
    }

    fn replace_text(&self, _translated: &str) -> Result<()> {
        Err(anyhow!("macOS replace_text planned for Phase 3"))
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
            accessibility_granted: false,
            message: Some("macOS 辅助功能适配将在 Phase 3 提供".to_string()),
        }
    }
}
