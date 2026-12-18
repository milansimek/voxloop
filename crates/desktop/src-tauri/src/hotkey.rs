//! Cross-platform Push-to-Talk hotkey backend trait, lifecycle manager, and event emitter.

use crate::{AppState, tray};
use tauri::{AppHandle, Emitter, Manager};
use tracing::warn;
use voxloop_desktop_core::{HotkeyConfig, PTT_START_EVENT, PTT_STOP_EVENT};

/// Trait implemented by every OS-specific Push-to-Talk hotkey backend.
pub trait HotkeyBackend: Send + Sync {
    /// Human-readable backend identifier (e.g. `"evdev"`, `"portal"`, `"windows-global-shortcut"`).
    fn name(&self) -> &'static str;
    /// Optional human-readable live status detail (e.g. attached keyboard count).
    fn detail(&self) -> Option<String> {
        None
    }
    /// Open an interactive shortcut configuration UI if supported by the backend.
    fn configure(&self) -> Result<(), String> {
        Err("Shortcut configuration dialog is only available with xdg-desktop-portal.".to_string())
    }
    /// Stop listening and release all OS resources cleanly without requiring an app restart.
    fn stop(&mut self);
}

/// Manages the currently active hotkey backend and supports live reconfiguration.
pub struct HotkeyManager {
    config: HotkeyConfig,
    active: Option<Box<dyn HotkeyBackend>>,
    last_error: Option<String>,
}

impl HotkeyManager {
    pub fn new(initial_config: HotkeyConfig) -> Self {
        Self {
            config: initial_config,
            active: None,
            last_error: None,
        }
    }

    pub fn config(&self) -> &HotkeyConfig {
        &self.config
    }

    pub fn active_backend_name(&self) -> Option<&'static str> {
        self.active.as_ref().map(|b| b.name())
    }

    pub fn active_detail(&self) -> Option<String> {
        self.active.as_ref().and_then(|b| b.detail())
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Open the active backend's interactive shortcut configuration UI, if supported.
    pub fn configure_active(&self) -> Result<(), String> {
        match self.active.as_ref() {
            Some(backend) => backend.configure(),
            None => Err("No active Push-to-Talk hotkey backend.".to_string()),
        }
    }

    /// Stop any running backend and start the newly requested backend for `config`.
    pub fn apply_config(&mut self, app: &AppHandle, config: HotkeyConfig) -> Result<(), String> {
        if let Some(mut prev) = self.active.take() {
            prev.stop();
        }
        self.config = config.clone();

        match start_platform_backend(app, &config) {
            Ok(backend) => {
                self.active = Some(backend);
                self.last_error = None;
                Ok(())
            }
            Err(err) => {
                self.last_error = Some(err.clone());
                Err(err)
            }
        }
    }
}

impl Drop for HotkeyManager {
    fn drop(&mut self) {
        if let Some(mut prev) = self.active.take() {
            prev.stop();
        }
    }
}

fn start_platform_backend(
    app: &AppHandle,
    config: &HotkeyConfig,
) -> Result<Box<dyn HotkeyBackend>, String> {
    #[cfg(target_os = "linux")]
    {
        crate::hotkey_linux::start_backend(app, config)
    }

    #[cfg(target_os = "windows")]
    {
        crate::hotkey_windows::start_backend(app, config)
    }

    #[cfg(target_os = "macos")]
    {
        crate::hotkey_macos::start_backend(app, config)
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        let _ = (app, config);
        Err("Global Push-to-Talk hotkeys are only supported on Linux, Windows, and macOS.".to_string())
    }
}

/// Update tray recording state, ensure popover is ready, and emit `voxloop:ptt-start`.
pub fn emit_ptt_start(app: &AppHandle) {
    if let Ok(mut tray_state) = app.state::<AppState>().tray.lock() {
        tray_state.recording = true;
    }

    let app_main = app.clone();
    if let Err(err) = app.run_on_main_thread(move || {
        tray::refresh_tray_icon(&app_main);
        tray::ensure_window_visible_for_ptt(&app_main);
    }) {
        warn!("Failed to dispatch PTT start UI update to main thread: {err}");
    }

    if let Err(err) = app.emit(PTT_START_EVENT, ()) {
        warn!("Failed to emit {PTT_START_EVENT}: {err}");
    }
}

/// Clear tray recording state and emit `voxloop:ptt-stop`.
pub fn emit_ptt_stop(app: &AppHandle) {
    let was_recording = if let Ok(mut tray_state) = app.state::<AppState>().tray.lock() {
        let prev = tray_state.recording;
        tray_state.recording = false;
        prev
    } else {
        false
    };

    if was_recording {
        let app_main = app.clone();
        if let Err(err) = app.run_on_main_thread(move || {
            tray::refresh_tray_icon(&app_main);
        }) {
            warn!("Failed to dispatch PTT stop tray update to main thread: {err}");
        }
    }

    if let Err(err) = app.emit(PTT_STOP_EVENT, ()) {
        warn!("Failed to emit {PTT_STOP_EVENT}: {err}");
    }
}
