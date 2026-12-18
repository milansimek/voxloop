//! macOS Push-to-Talk global hotkey backend via `tauri-plugin-global-shortcut`.

use crate::hotkey::{HotkeyBackend, emit_ptt_start, emit_ptt_stop};
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tracing::info;
use voxloop_desktop_core::HotkeyConfig;

/// Start the macOS global shortcut backend (`CommandOrControl+Shift+Space`, `F8`, `F13`).
pub fn start_backend(
    app: &AppHandle,
    config: &HotkeyConfig,
) -> Result<Box<dyn HotkeyBackend>, String> {
    let shortcut_str = config.key.effective_macos_shortcut();
    let manager = app.global_shortcut();

    let _ = manager.unregister_all();
    manager
        .on_shortcut(shortcut_str, |app, _shortcut, event| match event.state() {
            ShortcutState::Pressed => emit_ptt_start(app),
            ShortcutState::Released => emit_ptt_stop(app),
        })
        .map_err(|err| format!("Failed to register macOS global shortcut '{shortcut_str}': {err}"))?;

    info!(shortcut = shortcut_str, "Registered macOS global Push-to-Talk shortcut");

    Ok(Box::new(MacosGlobalShortcutBackend {
        app: app.clone(),
        shortcut: shortcut_str,
    }))
}

struct MacosGlobalShortcutBackend {
    app: AppHandle,
    shortcut: &'static str,
}

impl HotkeyBackend for MacosGlobalShortcutBackend {
    fn name(&self) -> &'static str {
        "macos-global-shortcut"
    }

    fn detail(&self) -> Option<String> {
        Some(format!("Shortcut: {}", self.shortcut))
    }

    fn stop(&mut self) {
        let _ = self.app.global_shortcut().unregister_all();
        emit_ptt_stop(&self.app);
    }
}
