mod audio_capture;
mod hotkey;
#[cfg(target_os = "linux")]
mod hotkey_linux;
#[cfg(target_os = "macos")]
mod hotkey_macos;
#[cfg(target_os = "windows")]
mod hotkey_windows;
mod tray;
mod window_control;

use crate::audio_capture::NativeAudioCapture;
use crate::hotkey::HotkeyManager;
use crate::tray::TrayState;
use serde::Serialize;
use std::path::PathBuf;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::process::{Command, Stdio};
use std::str::FromStr;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tracing::{info, warn};
use voxloop_desktop_core::{
    DEFAULT_TRANSITION_SUPPRESS_MS, DesktopConfig, HUD_ACTION_EVENT, HUD_STATE_EVENT, HotkeyConfig,
    MIN_FLOATING_HEIGHT, MIN_FLOATING_WIDTH, MonitorInfo, PopoverSize, RecordingIndicatorMode,
    ScreenshotMode, ScreenshotNoticePayload, WINDOW_MODE_CHANGED_EVENT, WindowActionEvent,
    WindowActionResult, WindowMode, clamp_ui_zoom, encode_base64,
};

const HOTKEY_CONFIG_FILENAME: &str = "hotkey.json";
const WINDOW_CONFIG_FILENAME: &str = "window.json";

/// Shared desktop application state managed by Tauri.
pub struct AppState {
    pub tray: Mutex<TrayState>,
    pub hotkeys: Mutex<HotkeyManager>,
    pub audio: NativeAudioCapture,
    pub screenshot_notice: Mutex<Option<ScreenshotNoticePayload>>,
}

impl AppState {
    fn new(initial_config: HotkeyConfig, initial_desktop_cfg: DesktopConfig) -> Self {
        Self {
            tray: Mutex::new(TrayState::new(initial_desktop_cfg)),
            hotkeys: Mutex::new(HotkeyManager::new(initial_config)),
            audio: NativeAudioCapture::new(),
            screenshot_notice: Mutex::new(None),
        }
    }
}

/// Diagnostic snapshot returned by `get_ptt_status`.
#[derive(Debug, Clone, Serialize)]
pub struct PttStatus {
    pub backend: String,
    pub key: String,
    pub active_backend: Option<String>,
    pub detail: Option<String>,
    pub error: Option<String>,
}

fn config_file_path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join(HOTKEY_CONFIG_FILENAME))
}

fn window_config_file_path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join(WINDOW_CONFIG_FILENAME))
}

fn load_initial_desktop_config(app: &AppHandle) -> DesktopConfig {
    let Some(path) = window_config_file_path(app) else {
        return DesktopConfig::default();
    };

    match DesktopConfig::load_from_path(&path) {
        Ok(Some(cfg)) => cfg,
        Ok(None) => DesktopConfig::default(),
        Err(err) => {
            warn!("Failed to read {}: {err}; using defaults", path.display());
            DesktopConfig::default()
        }
    }
}

pub(crate) fn persist_desktop_config(app: &AppHandle, cfg: &DesktopConfig) {
    if let Some(path) = window_config_file_path(app) {
        if let Err(err) = cfg.save_to_path(&path) {
            warn!("Failed to persist desktop config to {}: {err}", path.display());
        }
    }
}

fn load_initial_hotkey_config(app: &AppHandle) -> HotkeyConfig {
    let default_cfg = HotkeyConfig::default_for_current_os();
    let Some(path) = config_file_path(app) else {
        return default_cfg;
    };

    match HotkeyConfig::load_from_path(&path) {
        Ok(Some(cfg)) => {
            if cfg.validate_for_current_os().is_ok() {
                cfg
            } else {
                warn!("Persisted hotkey config at {} is invalid for this OS; falling back to default", path.display());
                default_cfg
            }
        }
        Ok(None) => default_cfg,
        Err(err) => {
            warn!("Failed to read {}: {err}; using defaults", path.display());
            default_cfg
        }
    }
}

/// Resize the main window in Floating mode using direct LogicalSize updates
/// (reliable on KDE Wayland where `gtk_window_begin_resize_drag` ignores JS IPC serials).
#[tauri::command]
fn set_window_size(
    app: AppHandle,
    state: State<'_, AppState>,
    width: f64,
    height: f64,
) -> Result<(), String> {
    let is_floating = state
        .tray
        .lock()
        .map(|t| t.window_mode == WindowMode::Floating)
        .unwrap_or(false);
    if !is_floating {
        return Ok(());
    }
    let w = width.clamp(MIN_FLOATING_WIDTH as f64, 2560.0);
    let h = height.clamp(MIN_FLOATING_HEIGHT as f64, 1800.0);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_resizable(true);
        let _ = window.set_size(tauri::LogicalSize::new(w, h));
    }
    Ok(())
}

/// Minimize the main window.
#[tauri::command]
fn minimize_window(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(tray::MAIN_WINDOW_LABEL) {
        window
            .minimize()
            .map_err(|e| format!("failed to minimize window: {e}"))?;
    }
    Ok(())
}

/// Toggle maximize/restore on the main window when in Floating mode.
#[tauri::command]
fn toggle_maximize_window(app: AppHandle, state: State<'_, AppState>) -> Result<bool, String> {
    let is_floating = state
        .tray
        .lock()
        .map(|t| t.window_mode == WindowMode::Floating)
        .unwrap_or(false);
    if !is_floating {
        return Ok(false);
    }
    let Some(window) = app.get_webview_window(tray::MAIN_WINDOW_LABEL) else {
        return Ok(false);
    };
    let currently_maximized = window.is_maximized().unwrap_or(false);
    if currently_maximized {
        window
            .unmaximize()
            .map_err(|e| format!("failed to restore window: {e}"))?;
        Ok(false)
    } else {
        window
            .maximize()
            .map_err(|e| format!("failed to maximize window: {e}"))?;
        Ok(true)
    }
}

/// Return whether the main window is currently maximized.
#[tauri::command]
fn is_window_maximized(app: AppHandle) -> bool {
    app.get_webview_window(tray::MAIN_WINDOW_LABEL)
        .and_then(|window| window.is_maximized().ok())
        .unwrap_or(false)
}

/// Update the system tray badge icon with the current unread waiting-message count.
#[tauri::command]
fn set_unread_count(app: AppHandle, state: State<'_, AppState>, count: usize) {
    if let Ok(mut tray_state) = state.tray.lock() {
        tray_state.unread_count = count;
    }
    tray::refresh_tray_icon(&app);
}

/// Update the system tray icon muted state for Do Not Disturb.
#[tauri::command]
fn set_dnd(app: AppHandle, state: State<'_, AppState>, enabled: bool) {
    if let Ok(mut tray_state) = state.tray.lock() {
        tray_state.dnd = enabled;
    }
    tray::refresh_tray_icon(&app);
}

/// Persist Push-to-Talk hotkey configuration and dynamically restart the active backend.
#[tauri::command]
fn set_ptt_config(
    app: AppHandle,
    state: State<'_, AppState>,
    backend: String,
    key: String,
) -> Result<(), String> {
    let cfg = HotkeyConfig::parse(&backend, &key).map_err(|e| e.to_string())?;
    cfg.validate_for_current_os().map_err(|e| e.to_string())?;

    if let Some(path) = config_file_path(&app) {
        if let Err(err) = cfg.save_to_path(&path) {
            warn!("Failed to persist hotkey config to {}: {err}", path.display());
        }
    }

    let mut manager = state
        .hotkeys
        .lock()
        .map_err(|_| "hotkey manager lock poisoned".to_string())?;
    manager.apply_config(&app, cfg)?;
    Ok(())
}

/// Query current Push-to-Talk backend status and any startup/permission error.
#[tauri::command]
fn get_ptt_status(state: State<'_, AppState>) -> Result<PttStatus, String> {
    let manager = state
        .hotkeys
        .lock()
        .map_err(|_| "hotkey manager lock poisoned".to_string())?;
    Ok(PttStatus {
        backend: manager.config().backend.as_str().to_string(),
        key: manager.config().key.as_str().to_string(),
        active_backend: manager.active_backend_name().map(ToString::to_string),
        detail: manager.active_detail(),
        error: manager.last_error().map(ToString::to_string),
    })
}

/// Trigger the interactive shortcut configuration UI (xdg-desktop-portal on Linux).
#[tauri::command]
fn configure_ptt_shortcut(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    tray::suppress_blur_for(&app, Duration::from_secs(10));
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut manager = state
        .hotkeys
        .lock()
        .map_err(|_| "hotkey manager lock poisoned".to_string())?;
    match manager.configure_active() {
        Ok(()) => Ok(()),
        Err(err) => {
            #[cfg(target_os = "linux")]
            if manager.config().backend == voxloop_desktop_core::LinuxHotkeyBackend::Portal {
                warn!(
                    error = %err,
                    "Portal shortcut session was not active; restarting portal backend before configuring"
                );
                let cfg = manager.config().clone();
                manager.apply_config(&app, cfg)?;
                return manager.configure_active();
            }
            Err(err)
        }
    }
}

/// Return the active desktop window mode (`"popover"` or `"floating"`).
#[tauri::command]
fn get_window_mode(state: State<'_, AppState>) -> Result<String, String> {
    let tray_state = state
        .tray
        .lock()
        .map_err(|_| "tray state lock poisoned".to_string())?;
    Ok(tray_state.window_mode.as_str().to_string())
}

/// Switch between `"popover"` and `"floating"` window modes, persisting to `window.json`.
#[tauri::command]
fn set_window_mode(
    app: AppHandle,
    state: State<'_, AppState>,
    mode: String,
) -> Result<String, String> {
    let parsed = WindowMode::from_str(&mode).map_err(|e| e.to_string())?;
    let next_cfg = {
        let mut tray_state = state
            .tray
            .lock()
            .map_err(|_| "tray state lock poisoned".to_string())?;
        tray_state.window_mode = parsed;
        tray_state.desktop_config()
    };
    persist_desktop_config(&app, &next_cfg);
    tray::apply_window_mode(&app, parsed, false);
    if let Err(err) = app.emit(WINDOW_MODE_CHANGED_EVENT, parsed.as_str()) {
        warn!("Failed to emit {WINDOW_MODE_CHANGED_EVENT}: {err}");
    }
    Ok(parsed.as_str().to_string())
}

/// Enumerate active monitors in logical coordinates for the in-app popover monitor picker.
#[tauri::command]
fn list_monitors(app: AppHandle) -> Result<Vec<MonitorInfo>, String> {
    Ok(tray::enumerate_monitors(&app))
}

/// Return the preferred popover monitor name (`None` = automatic / primary monitor).
#[tauri::command]
fn get_popover_monitor(state: State<'_, AppState>) -> Result<Option<String>, String> {
    let tray_state = state
        .tray
        .lock()
        .map_err(|_| "tray state lock poisoned".to_string())?;
    Ok(tray_state.popover_monitor.clone())
}

/// Set or clear the preferred popover monitor, persisting `window.json` and moving the window
/// immediately while keeping it open and focused.
#[tauri::command]
async fn set_popover_monitor(
    app: AppHandle,
    state: State<'_, AppState>,
    monitor: Option<String>,
) -> Result<Option<String>, String> {
    let normalized = monitor.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    });

    tray::suppress_blur_for_transition(&app, Duration::from_millis(DEFAULT_TRANSITION_SUPPRESS_MS));

    let next_cfg = {
        let mut tray_state = state
            .tray
            .lock()
            .map_err(|_| "tray state lock poisoned".to_string())?;
        tray_state.popover_monitor = normalized.clone();
        #[cfg(target_os = "linux")]
        {
            tray_state.last_kwin_hud_monitor = None;
            tray_state.last_kwin_hud_pref = None;
        }
        tray_state.desktop_config()
    };

    persist_desktop_config(&app, &next_cfg);

    #[cfg(target_os = "linux")]
    {
        let app_kwin = app.clone();
        let monitor_kwin = next_cfg.popover_monitor.clone();
        let size_kwin = next_cfg.popover_size;
        let zoom_kwin = next_cfg.ui_zoom;
        tauri::async_runtime::spawn_blocking(move || {
            tray::sync_kde_kwin_popover_rule(
                &app_kwin,
                monitor_kwin.as_deref(),
                size_kwin,
                zoom_kwin,
            )?;
            let _ = tray::sync_kde_kwin_hud_rules(&app_kwin, monitor_kwin.as_deref());
            Ok::<(), String>(())
        })
        .await
        .map_err(|e| format!("failed syncing KDE KWin popover rule: {e}"))??;
    }

    tray::refresh_popover_geometry(&app, true).await;
    Ok(normalized)
}

/// Return the active popover window size preset (`"small"`, `"medium"`, or `"large"`).
#[tauri::command]
fn get_popover_size(state: State<'_, AppState>) -> Result<String, String> {
    let tray_state = state
        .tray
        .lock()
        .map_err(|_| "tray state lock poisoned".to_string())?;
    Ok(tray_state.popover_size.as_str().to_string())
}

/// Set the popover window size preset (`"small"`, `"medium"`, or `"large"`), persisting `window.json`
/// and resizing/repositioning immediately when in Popover mode without closing the popover.
#[tauri::command]
async fn set_popover_size(
    app: AppHandle,
    state: State<'_, AppState>,
    size: String,
) -> Result<String, String> {
    let parsed = PopoverSize::from_str(&size).map_err(|e| e.to_string())?;

    tray::suppress_blur_for_transition(&app, Duration::from_millis(DEFAULT_TRANSITION_SUPPRESS_MS));

    let next_cfg = {
        let mut tray_state = state
            .tray
            .lock()
            .map_err(|_| "tray state lock poisoned".to_string())?;
        tray_state.popover_size = parsed;
        tray_state.desktop_config()
    };

    persist_desktop_config(&app, &next_cfg);

    #[cfg(target_os = "linux")]
    {
        let app_kwin = app.clone();
        let monitor_kwin = next_cfg.popover_monitor.clone();
        let size_kwin = next_cfg.popover_size;
        let zoom_kwin = next_cfg.ui_zoom;
        tauri::async_runtime::spawn_blocking(move || {
            tray::sync_kde_kwin_popover_rule(
                &app_kwin,
                monitor_kwin.as_deref(),
                size_kwin,
                zoom_kwin,
            )
        })
        .await
        .map_err(|e| format!("failed syncing KDE KWin popover rule: {e}"))??;
    }

    tray::refresh_popover_geometry(&app, false).await;
    Ok(parsed.as_str().to_string())
}

/// Return the active Push-to-Talk recording indicator mode (`"full"`, `"compact"`, or `"pill"`).
#[tauri::command]
fn get_recording_indicator(state: State<'_, AppState>) -> Result<String, String> {
    let tray_state = state
        .tray
        .lock()
        .map_err(|_| "tray state lock poisoned".to_string())?;
    Ok(tray_state.recording_indicator.as_str().to_string())
}

/// Set the Push-to-Talk recording indicator mode (`"full"`, `"compact"`, or `"pill"`),
/// persisting `window.json` and returning the updated `DesktopConfig`.
#[tauri::command]
fn set_recording_indicator(
    app: AppHandle,
    state: State<'_, AppState>,
    mode: String,
) -> Result<DesktopConfig, String> {
    let parsed = RecordingIndicatorMode::from_str(&mode).map_err(|e| e.to_string())?;
    let (next_cfg, hud_monitor) = {
        let mut tray_state = state
            .tray
            .lock()
            .map_err(|_| "tray state lock poisoned".to_string())?;
        tray_state.recording_indicator = parsed;
        let mon = tray_state
            .popover_monitor
            .clone()
            .or_else(|| tray_state.last_tray_monitor.clone());
        (tray_state.desktop_config(), mon)
    };

    persist_desktop_config(&app, &next_cfg);

    if parsed == RecordingIndicatorMode::Full {
        let app_main = app.clone();
        let _ = app.run_on_main_thread(move || {
            tray::hide_recording_overlay(&app_main);
        });
    } else {
        #[cfg(target_os = "linux")]
        {
            let app_kwin = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                if let Err(err) = tray::sync_kde_kwin_hud_rules(&app_kwin, hud_monitor.as_deref()) {
                    warn!("Failed syncing KDE KWin recording HUD rules: {err}");
                }
            });
        }
        #[cfg(not(target_os = "linux"))]
        let _ = hud_monitor;

        let app_main = app.clone();
        let _ = app.run_on_main_thread(move || {
            tray::init_recording_hud_window(&app_main, parsed);
        });
    }

    Ok(next_cfg)
}

/// Return the active native WebView UI zoom factor (`0.80..=1.60`).
#[tauri::command]
fn get_ui_zoom(state: State<'_, AppState>) -> Result<f64, String> {
    let tray_state = state
        .tray
        .lock()
        .map_err(|_| "tray state lock poisoned".to_string())?;
    Ok(tray_state.ui_zoom)
}

/// Set the native WebView UI zoom factor (`0.80..=1.60`), persisting `window.json`,
/// applying crisp native zoom to `"main"`, syncing KDE KWin popover rules on Linux,
/// and immediately resizing/repositioning the window to match the zoomed layout.
#[tauri::command]
async fn set_ui_zoom(
    app: AppHandle,
    state: State<'_, AppState>,
    zoom: f64,
) -> Result<DesktopConfig, String> {
    let clamped = clamp_ui_zoom(zoom);

    tray::suppress_blur_for_transition(&app, Duration::from_millis(DEFAULT_TRANSITION_SUPPRESS_MS));

    let next_cfg = {
        let mut tray_state = state
            .tray
            .lock()
            .map_err(|_| "tray state lock poisoned".to_string())?;
        tray_state.ui_zoom = clamped;
        tray_state.desktop_config()
    };

    persist_desktop_config(&app, &next_cfg);

    {
        let app_zoom = app.clone();
        let (tx, mut rx) = tauri::async_runtime::channel::<Result<(), String>>(1);
        app.run_on_main_thread(move || {
            let res =
                if let Some(main_window) = app_zoom.get_webview_window(tray::MAIN_WINDOW_LABEL) {
                    main_window
                        .set_zoom(clamped)
                        .map_err(|e| format!("failed to set WebView zoom: {e}"))
                } else {
                    Ok(())
                };
            let _ = tx.try_send(res);
        })
        .map_err(|e| format!("failed to dispatch WebView zoom update: {e}"))?;
        if let Some(res) = rx.recv().await {
            res?;
        }
    }

    #[cfg(target_os = "linux")]
    {
        let app_kwin = app.clone();
        let monitor_kwin = next_cfg.popover_monitor.clone();
        let size_kwin = next_cfg.popover_size;
        let zoom_kwin = next_cfg.ui_zoom;
        tauri::async_runtime::spawn_blocking(move || {
            tray::sync_kde_kwin_popover_rule(
                &app_kwin,
                monitor_kwin.as_deref(),
                size_kwin,
                zoom_kwin,
            )
        })
        .await
        .map_err(|e| format!("failed syncing KDE KWin popover rule: {e}"))??;
    }

    match next_cfg.mode {
        WindowMode::Popover => {
            tray::refresh_popover_geometry(&app, false).await;
        }
        WindowMode::Floating => {
            tray::resize_floating_window_for_zoom(&app, clamped).await;
        }
    }

    Ok(next_cfg)
}

/// Hide the secondary `"recording-hud"` overlay window.
#[tauri::command]
fn hide_recording_overlay(app: AppHandle) -> Result<(), String> {
    let app_main = app.clone();
    app.run_on_main_thread(move || {
        tray::hide_recording_overlay(&app_main);
    })
    .map_err(|e| format!("failed to hide recording overlay: {e}"))
}

/// Hide `"recording-hud"` and show/focus the `"main"` VoxLoop window.
#[tauri::command]
fn expand_recording_overlay_to_main(app: AppHandle) -> Result<(), String> {
    let app_main = app.clone();
    app.run_on_main_thread(move || {
        tray::expand_recording_overlay_to_main(&app_main);
    })
    .map_err(|e| format!("failed to expand recording overlay to main: {e}"))
}

/// Emit `"voxloop:hud-state"` to `"recording-hud"` and manage overlay visibility/sizing.
#[tauri::command]
fn sync_recording_hud_state(app: AppHandle, payload: serde_json::Value) -> Result<(), String> {
    tray::handle_hud_state_sync(&app, &payload);
    app.emit_to(tray::RECORDING_HUD_WINDOW_LABEL, HUD_STATE_EVENT, payload)
        .map_err(|e| format!("failed to emit {HUD_STATE_EVENT}: {e}"))
}

/// Emit `"voxloop:hud-action"` from `"recording-hud"` back to the `"main"` window.
#[tauri::command]
fn send_recording_hud_action(app: AppHandle, action: serde_json::Value) -> Result<(), String> {
    let action_type = action.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if matches!(action_type, "stop" | "cancel") {
        let was_recording = app
            .state::<AppState>()
            .tray
            .lock()
            .map(|mut t| {
                let prev = t.recording;
                t.recording = false;
                prev
            })
            .unwrap_or(false);
        if was_recording {
            let app_main = app.clone();
            let _ = app.run_on_main_thread(move || {
                tray::refresh_tray_icon(&app_main);
            });
        }
    }
    app.emit_to(tray::MAIN_WINDOW_LABEL, HUD_ACTION_EVENT, action)
        .map_err(|e| format!("failed to emit {HUD_ACTION_EVENT}: {e}"))
}

/// Report whether native OS microphone capture is available on this desktop platform.
#[tauri::command]
fn has_native_audio_capture(state: State<'_, AppState>) -> bool {
    state.audio.is_supported()
}

/// Start native OS microphone capture (16 kHz mono PCM) off the main UI thread.
#[tauri::command]
async fn start_native_recording(app: AppHandle) -> Result<(), String> {
    let app_bg = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_bg.state::<AppState>();
        state.audio.start(app_bg.clone())
    })
    .await
    .map_err(|e| format!("failed starting native audio capture task: {e}"))?
}

/// Stop native OS microphone capture and return raw 16 kHz mono WAV bytes.
#[tauri::command]
async fn stop_native_recording(app: AppHandle) -> Result<tauri::ipc::Response, String> {
    let app_bg = app.clone();
    let wav = tauri::async_runtime::spawn_blocking(move || {
        let state = app_bg.state::<AppState>();
        state.audio.stop_and_encode_wav()
    })
    .await
    .map_err(|e| format!("failed stopping native audio capture task: {e}"))??;
    Ok(tauri::ipc::Response::new(wav))
}

/// Cancel and discard any active native OS microphone capture.
#[tauri::command]
async fn cancel_native_recording(app: AppHandle) -> Result<(), String> {
    let app_bg = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_bg.state::<AppState>();
        state.audio.cancel();
    })
    .await
    .map_err(|e| format!("failed cancelling native audio capture task: {e}"))?;
    Ok(())
}

/// JSON payload returned by `capture_screenshot`.
#[derive(Debug, Clone, Serialize)]
pub struct ScreenshotResponse {
    pub data_base64: String,
    pub mime: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bytes: usize,
    pub mode: String,
}

const SCREENSHOT_HIDE_SETTLE_MS: u64 = 220;

/// Decide whether `"main"` should be temporarily hidden (and later restored) during a screenshot.
///
/// - Never hides `"main"` if it is already hidden or for full-screen / monitor / clipboard modes.
/// - Always hides `"main"` in `WindowMode::Popover` (it is always-on-top over the active screen
///   and has a compositor rule restoring its exact anchor).
/// - In `WindowMode::Floating`, only hides `"main"` when it is currently focused; an unfocused
///   floating window is left mapped so Wayland compositors preserve its dragged monitor/position.
fn should_hide_main_window_for_screenshot(
    mode: ScreenshotMode,
    window_mode: WindowMode,
    main_visible: bool,
    main_focused: bool,
) -> bool {
    if !main_visible {
        return false;
    }
    if !matches!(
        mode,
        ScreenshotMode::ActiveWindow | ScreenshotMode::StrictActiveWindow | ScreenshotMode::Region
    ) {
        return false;
    }
    match window_mode {
        WindowMode::Popover => true,
        WindowMode::Floating => main_focused,
    }
}

/// Capture a native desktop screenshot (`active_window`, `current_monitor`, `region`, or `clipboard`)
/// on a blocking worker thread so the UI never freezes.
///
/// When triggered for `active_window`, `strict_active_window`, or `region` while `"main"` is visible
/// in Popover mode (or while a Floating `"main"` window itself is focused), the window is briefly
/// hidden for 220 ms so the OS captures the underlying application and restored immediately after
/// capture completes. An unfocused Floating window is left untouched so Wayland preserves its
/// monitor and position.
#[tauri::command]
async fn capture_screenshot(app: AppHandle, mode: String) -> Result<ScreenshotResponse, String> {
    let parsed_mode = match ScreenshotMode::from_str(&mode) {
        Ok(parsed) => parsed,
        Err(err) => {
            warn!(mode = %mode, error = %err, "Desktop screenshot capture failed");
            return Err(err);
        }
    };
    let may_hide_main = matches!(
        parsed_mode,
        ScreenshotMode::ActiveWindow | ScreenshotMode::StrictActiveWindow | ScreenshotMode::Region
    );
    let should_hide_hud = matches!(
        parsed_mode,
        ScreenshotMode::ActiveWindow
            | ScreenshotMode::StrictActiveWindow
            | ScreenshotMode::Region
            | ScreenshotMode::CurrentMonitor
            | ScreenshotMode::FullDesktop
    );

    let (main_was_hidden, hud_was_hidden) = if may_hide_main || should_hide_hud {
        let (tx, mut rx) = tauri::async_runtime::channel::<(bool, bool)>(1);
        let app_hide = app.clone();
        if app
            .run_on_main_thread(move || {
                let hid_main = if may_hide_main {
                    let window_mode = app_hide
                        .state::<AppState>()
                        .tray
                        .lock()
                        .ok()
                        .map(|t| t.window_mode)
                        .unwrap_or(WindowMode::Popover);
                    let (visible, focused) = app_hide
                        .get_webview_window(tray::MAIN_WINDOW_LABEL)
                        .map(|w| {
                            (
                                w.is_visible().unwrap_or(false),
                                w.is_focused().unwrap_or(false),
                            )
                        })
                        .unwrap_or((false, false));
                    let hide = should_hide_main_window_for_screenshot(
                        parsed_mode,
                        window_mode,
                        visible,
                        focused,
                    );
                    if hide {
                        tray::hide_window(&app_hide);
                    }
                    hide
                } else {
                    false
                };
                let hid_hud = if should_hide_hud {
                    let hud = app_hide.get_webview_window(tray::RECORDING_HUD_WINDOW_LABEL);
                    let visible = hud
                        .as_ref()
                        .and_then(|w| w.is_visible().ok())
                        .unwrap_or(false);
                    if visible {
                        if let Some(hud_win) = hud {
                            let _ = hud_win.hide();
                        }
                    }
                    visible
                } else {
                    false
                };
                let _ = tx.try_send((hid_main, hid_hud));
            })
            .is_ok()
        {
            rx.recv().await.unwrap_or((false, false))
        } else {
            (false, false)
        }
    } else {
        (false, false)
    };

    let hid_any = main_was_hidden || hud_was_hidden;
    let capture_res = tauri::async_runtime::spawn_blocking(move || {
        if hid_any {
            std::thread::sleep(Duration::from_millis(SCREENSHOT_HIDE_SETTLE_MS));
        }
        let shot = voxloop_desktop_core::screenshot::capture_screenshot(parsed_mode)?;
        let bytes = shot.png_bytes.len();
        let data_base64 = encode_base64(&shot.png_bytes);
        Ok::<ScreenshotResponse, String>(ScreenshotResponse {
            data_base64,
            mime: shot.mime,
            width: shot.width,
            height: shot.height,
            bytes,
            mode: shot.mode.as_str().to_string(),
        })
    })
    .await
    .map_err(|e| format!("failed running screenshot capture task: {e}"));

    if main_was_hidden || hud_was_hidden {
        let app_show = app.clone();
        let _ = app.run_on_main_thread(move || {
            if main_was_hidden {
                tray::show_window(&app_show);
            }
            if hud_was_hidden {
                let hud_still_active = app_show
                    .state::<AppState>()
                    .tray
                    .lock()
                    .ok()
                    .is_some_and(|t| t.hud_active_mode.is_some());
                if hud_still_active {
                    if let Some(hud_win) =
                        app_show.get_webview_window(tray::RECORDING_HUD_WINDOW_LABEL)
                    {
                        let _ = hud_win.show();
                    }
                }
            }
        });
    }

    let result = capture_res.and_then(|inner| inner);
    if let Err(ref err) = result {
        warn!(mode = %mode, error = %err, "Desktop screenshot capture failed");
    }
    result
}

/// Return whether remote desktop window control is enabled.
#[tauri::command]
fn get_remote_window_control(state: State<'_, AppState>) -> Result<bool, String> {
    let tray_state = state
        .tray
        .lock()
        .map_err(|_| "tray state lock poisoned".to_string())?;
    Ok(tray_state.remote_window_control)
}

/// Enable or disable remote desktop window control, persisting `window.json`.
#[tauri::command]
fn set_remote_window_control(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<bool, String> {
    let next_cfg = {
        let mut tray_state = state
            .tray
            .lock()
            .map_err(|_| "tray state lock poisoned".to_string())?;
        tray_state.remote_window_control = enabled;
        tray_state.desktop_config()
    };
    persist_desktop_config(&app, &next_cfg);
    Ok(enabled)
}

/// Return the latest screenshot notice overlay payload so the `"screenshot-notice"` WebView
/// can hydrate immediately on first mount without missing an earlier `emit_to`.
#[tauri::command]
fn get_screenshot_notice_state(state: State<'_, AppState>) -> Option<ScreenshotNoticePayload> {
    state
        .screenshot_notice
        .lock()
        .ok()
        .and_then(|guard| guard.clone())
}

/// Execute a remote `window_action` SSE event on the local desktop and return the structured
/// `WindowActionResult` payload ready to post to `POST /api/v1/voice/desktop/window/result`.
#[tauri::command]
async fn execute_window_action(
    app: AppHandle,
    state: State<'_, AppState>,
    event: WindowActionEvent,
) -> Result<WindowActionResult, String> {
    let enabled = state
        .tray
        .lock()
        .map(|t| t.remote_window_control)
        .unwrap_or(true);
    Ok(window_control::execute_window_action(Some(app), event, enabled).await)
}

const MAX_EXTERNAL_URL_CHARS: usize = 4096;

fn validate_external_url(raw: &str) -> Result<String, String> {
    let url = raw.trim();
    if url.is_empty() {
        return Err("URL must not be empty".to_string());
    }
    if url.chars().count() > MAX_EXTERNAL_URL_CHARS {
        return Err(format!(
            "URL must not exceed {MAX_EXTERNAL_URL_CHARS} characters"
        ));
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("URL must not contain whitespace or control characters".to_string());
    }
    let rest = if url
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
    {
        &url[8..]
    } else if url
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
    {
        &url[7..]
    } else {
        return Err("URL must start with http:// or https://".to_string());
    };

    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(authority);
    let has_host = if host_port.starts_with('[') {
        host_port
            .split_once(']')
            .is_some_and(|(h, _)| h.len() > 1)
    } else {
        host_port.split(':').next().is_some_and(|h| !h.is_empty())
    };
    if !has_host {
        return Err("URL must include a valid host".to_string());
    }
    Ok(url.to_string())
}

/// Open an external `http://` or `https://` URL in the user's default system browser
/// without invoking a shell.
#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    let validated = validate_external_url(&url)?;

    #[cfg(target_os = "linux")]
    {
        Command::new("xdg-open")
            .arg(&validated)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("failed to launch browser via xdg-open: {e}"))?;
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use std::ptr;

        #[link(name = "shell32")]
        unsafe extern "system" {
            fn ShellExecuteW(
                hwnd: *mut std::ffi::c_void,
                lp_operation: *const u16,
                lp_file: *const u16,
                lp_parameters: *const u16,
                lp_directory: *const u16,
                n_show_cmd: i32,
            ) -> isize;
        }

        const SW_SHOWNORMAL: i32 = 1;

        let operation: Vec<u16> = OsStr::new("open")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let file: Vec<u16> = OsStr::new(&validated)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        // Direct Win32 ShellExecuteW avoids cmd.exe / shell metacharacter interpretation.
        let result = unsafe {
            ShellExecuteW(
                ptr::null_mut(),
                operation.as_ptr(),
                file.as_ptr(),
                ptr::null(),
                ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if result <= 32 {
            return Err(format!(
                "failed to launch browser via ShellExecuteW (code {result})"
            ));
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(&validated)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("failed to launch browser via open: {e}"))?;
        Ok(())
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        let _ = validated;
        Err("opening external URLs is not supported on this platform".to_string())
    }
}

#[cfg(target_os = "linux")]
fn disable_webkit_hidden_window_blockers(settings: &webkit2gtk::Settings, window_label: &str) {
    use glib::translate::ToGlibPtr;
    use std::ffi::{CStr, c_char, c_void};

    // WebKitGTK >= 2.42 enables `GetUserMediaRequiresFocus` and `HiddenPageDOMTimerThrottling`
    // by default. When "main" stays hidden in Pill / Compact HUD mode, `MediaDevices::getUserMedia`
    // defers indefinitely via `document->whenVisible(...)` and hidden-page timers throttle to >=1s.
    // Resolve WebKitFeature APIs dynamically so older WebKitGTK releases degrade gracefully.
    const DISABLE_FEATURES: &[&str] = &[
        "GetUserMediaRequiresFocus",
        "HiddenPageDOMTimerThrottling",
        "DOMTimersThrottling",
        "InterruptAudioOnPageVisibilityChange",
        "RequiresPageVisibilityToPlayAudio",
        "PageVisibilityBasedProcessSuppression",
        "ShouldTakeNearSuspendedAssertions",
        "HiddenPageCSSAnimationSuspension",
        "WindowFocusRestricted",
    ];

    unsafe extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    type GetAllFeaturesFn = unsafe extern "C" fn() -> *mut c_void;
    type ListLenFn = unsafe extern "C" fn(*mut c_void) -> usize;
    type ListGetFn = unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void;
    type FeatureIdFn = unsafe extern "C" fn(*mut c_void) -> *const c_char;
    type SetFeatureEnabledFn =
        unsafe extern "C" fn(*mut webkit2gtk::ffi::WebKitSettings, *mut c_void, glib::ffi::gboolean);
    type ListUnrefFn = unsafe extern "C" fn(*mut c_void);

    unsafe {
        let rtld_default: *mut c_void = std::ptr::null_mut();
        let p_all = dlsym(rtld_default, c"webkit_settings_get_all_features".as_ptr());
        let p_len = dlsym(rtld_default, c"webkit_feature_list_get_length".as_ptr());
        let p_get = dlsym(rtld_default, c"webkit_feature_list_get".as_ptr());
        let p_id = dlsym(rtld_default, c"webkit_feature_get_identifier".as_ptr());
        let p_set = dlsym(rtld_default, c"webkit_settings_set_feature_enabled".as_ptr());
        let p_unref = dlsym(rtld_default, c"webkit_feature_list_unref".as_ptr());

        if p_all.is_null()
            || p_len.is_null()
            || p_get.is_null()
            || p_id.is_null()
            || p_set.is_null()
            || p_unref.is_null()
        {
            warn!("WebKitGTK WebKitFeature API unavailable; hidden-window getUserMedia may block");
            return;
        }

        let get_all: GetAllFeaturesFn = std::mem::transmute(p_all);
        let list_len: ListLenFn = std::mem::transmute(p_len);
        let list_get: ListGetFn = std::mem::transmute(p_get);
        let feature_id: FeatureIdFn = std::mem::transmute(p_id);
        let set_enabled: SetFeatureEnabledFn = std::mem::transmute(p_set);
        let list_unref: ListUnrefFn = std::mem::transmute(p_unref);

        let list = get_all();
        if list.is_null() {
            return;
        }

        let settings_ptr = settings.to_glib_none().0;
        let mut disabled = Vec::new();
        let count = list_len(list);
        for idx in 0..count {
            let feat = list_get(list, idx);
            if feat.is_null() {
                continue;
            }
            let id_ptr = feature_id(feat);
            if id_ptr.is_null() {
                continue;
            }
            if let Ok(id_str) = CStr::from_ptr(id_ptr).to_str() {
                if DISABLE_FEATURES.contains(&id_str) {
                    set_enabled(settings_ptr, feat, glib::ffi::GFALSE);
                    disabled.push(id_str.to_string());
                }
            }
        }
        list_unref(list);

        if disabled.iter().any(|f| f == "GetUserMediaRequiresFocus") {
            info!(
                window = window_label,
                features = ?disabled,
                "Disabled WebKitGTK hidden-window media/timer restrictions on WebView"
            );
        } else {
            warn!(
                window = window_label,
                features = ?disabled,
                "WebKitGTK GetUserMediaRequiresFocus feature not found in feature list"
            );
        }
    }
}

#[cfg(target_os = "linux")]
fn configure_linux_webview_media(app: &AppHandle) {
    use glib::object::ObjectExt;
    use webkit2gtk::{PermissionRequestExt, SettingsExt, UserMediaPermissionRequest, WebViewExt};

    if let Some(window) = app.get_webview_window("main") {
        let result = window.with_webview(|webview| {
            let wv = webview.inner();
            if let Some(settings) = WebViewExt::settings(&wv) {
                settings.set_enable_media_stream(true);
                settings.set_enable_webaudio(true);
                settings.set_media_playback_requires_user_gesture(false);
                disable_webkit_hidden_window_blockers(&settings, tray::MAIN_WINDOW_LABEL);
            }
            wv.connect_permission_request(|_, req| {
                if req.is::<UserMediaPermissionRequest>() {
                    req.allow();
                    return true;
                }
                false
            });
        });
        if let Err(err) = result {
            warn!("Failed to configure WebKitGTK microphone permissions: {err}");
        }
    }

    if let Some(notice_window) = app.get_webview_window(tray::SCREENSHOT_NOTICE_WINDOW_LABEL) {
        if let Err(err) = notice_window.with_webview(|webview| {
            let wv = webview.inner();
            if let Some(settings) = WebViewExt::settings(&wv) {
                disable_webkit_hidden_window_blockers(
                    &settings,
                    tray::SCREENSHOT_NOTICE_WINDOW_LABEL,
                );
            }
        }) {
            warn!("Failed to configure WebKitGTK settings for screenshot-notice: {err}");
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn configure_linux_webview_media(_app: &AppHandle) {}

#[cfg(target_os = "linux")]
fn configure_linux_floating_resize(app: &AppHandle) {
    use gtk::gdk;
    use gtk::prelude::{GtkWindowExt, WidgetExt};

    let Some(window) = app.get_webview_window(tray::MAIN_WINDOW_LABEL) else {
        return;
    };
    let app_handle = app.clone();
    let result = window.with_webview(move |webview| {
        let wv = webview.inner();
        wv.connect_button_press_event(move |widget, ev| {
            if ev.button() != 1 || ev.event_type() != gdk::EventType::ButtonPress {
                return glib::Propagation::Proceed;
            }
            let is_floating = app_handle
                .state::<AppState>()
                .tray
                .lock()
                .map(|t| t.window_mode == WindowMode::Floating)
                .unwrap_or(false);
            if !is_floating {
                return glib::Propagation::Proceed;
            }

            let alloc = widget.allocation();
            let alloc_w = alloc.width() as f64;
            let alloc_h = alloc.height() as f64;
            if alloc_w <= 0.0 || alloc_h <= 0.0 {
                return glib::Propagation::Proceed;
            }
            let (x, y) = ev.position();
            let edge = if x >= alloc_w - 24.0 && y >= alloc_h - 24.0 {
                Some(gdk::WindowEdge::SouthEast)
            } else if x <= 18.0 && y >= alloc_h - 18.0 {
                Some(gdk::WindowEdge::SouthWest)
            } else if x >= alloc_w - 7.0 {
                Some(gdk::WindowEdge::East)
            } else if y >= alloc_h - 7.0 {
                Some(gdk::WindowEdge::South)
            } else if x <= 6.0 {
                Some(gdk::WindowEdge::West)
            } else {
                None
            };

            let Some(edge) = edge else {
                return glib::Propagation::Proceed;
            };

            if let Some(gtk_win) = app_handle
                .get_webview_window(tray::MAIN_WINDOW_LABEL)
                .and_then(|w| w.gtk_window().ok())
            {
                let (root_x, root_y) = ev.root();
                gtk_win.begin_resize_drag(
                    edge,
                    1,
                    root_x.round() as i32,
                    root_y.round() as i32,
                    ev.time(),
                );
                return glib::Propagation::Stop;
            }

            glib::Propagation::Proceed
        });
    });
    if let Err(err) = result {
        warn!("Failed to attach native Linux floating resize handler: {err}");
    }
}

#[cfg(not(target_os = "linux"))]
fn configure_linux_floating_resize(_app: &AppHandle) {}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();

    #[allow(unused_mut)]
    let mut builder = tauri::Builder::default().plugin(tauri_plugin_single_instance::init(
        |app, args, _cwd| {
            if args.iter().any(|arg| arg == "--toggle") {
                tray::toggle_window_cli(app);
            } else {
                tray::show_window(app);
            }
        },
    ));

    #[cfg(target_os = "windows")]
    {
        builder = builder.plugin(tauri_plugin_positioner::init());
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
        builder = builder.plugin(tauri_plugin_global_shortcut::Builder::new().build());
    }

    builder
        .setup(|app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let handle = app.handle();
            let initial_cfg = load_initial_hotkey_config(handle);
            let initial_desktop_cfg = load_initial_desktop_config(handle);
            let initial_mode = initial_desktop_cfg.mode;
            let startup_zoom = clamp_ui_zoom(initial_desktop_cfg.ui_zoom);
            let startup_indicator = initial_desktop_cfg.recording_indicator;
            #[cfg(target_os = "linux")]
            let startup_monitor = initial_desktop_cfg.popover_monitor.clone();
            #[cfg(target_os = "linux")]
            let startup_size = initial_desktop_cfg.popover_size;
            app.manage(AppState::new(initial_cfg.clone(), initial_desktop_cfg));

            tray::setup_tray(handle)?;
            #[cfg(target_os = "linux")]
            {
                if let Err(err) = tray::sync_kde_kwin_popover_rule(
                    handle,
                    startup_monitor.as_deref(),
                    startup_size,
                    startup_zoom,
                ) {
                    warn!("Failed to sync KDE KWin popover rule on startup: {err}");
                }
                if let Err(err) = tray::sync_kde_kwin_hud_rules(handle, startup_monitor.as_deref())
                {
                    warn!("Failed to sync KDE KWin recording HUD rules on startup: {err}");
                }
                if let Err(err) = tray::sync_kde_kwin_screenshot_notice_rule() {
                    warn!("Failed to sync KDE KWin screenshot notice rule on startup: {err}");
                }
            }
            tray::init_recording_hud_window(handle, startup_indicator);
            tray::init_screenshot_notice_window(handle);
            tray::apply_window_mode(handle, initial_mode, false);
            configure_linux_webview_media(handle);
            configure_linux_floating_resize(handle);
            if let Some(main_window) = handle.get_webview_window(tray::MAIN_WINDOW_LABEL) {
                if let Err(err) = main_window.set_zoom(startup_zoom) {
                    warn!("Failed to apply saved WebView zoom ({startup_zoom}): {err}");
                }
            }

            {
                let state = app.state::<AppState>();
                if let Ok(mut manager) = state.hotkeys.lock() {
                    if let Err(err) = manager.apply_config(handle, initial_cfg) {
                        warn!("Push-to-Talk hotkey backend did not start: {err}");
                    } else {
                        info!(
                            backend = manager.active_backend_name().unwrap_or("none"),
                            "Push-to-Talk hotkey backend active"
                        );
                    }
                }
            }

            if std::env::args().any(|arg| arg == "--toggle") {
                tray::show_window(handle);
            }

            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                // Keep secondary overlay windows ("recording-hud", "screenshot-notice") and "main"
                // alive across close requests by hiding instead of destroying them.
                api.prevent_close();
                if window.label() == tray::RECORDING_HUD_WINDOW_LABEL {
                    tray::on_recording_hud_hidden(window.app_handle());
                }
                let _ = window.hide();
            }
            WindowEvent::Focused(focused) => {
                // Only auto-hide the main popover on blur; never auto-hide overlays.
                if window.label() == tray::MAIN_WINDOW_LABEL {
                    tray::handle_window_focus_changed(window.app_handle(), *focused);
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            set_unread_count,
            set_dnd,
            set_ptt_config,
            get_ptt_status,
            configure_ptt_shortcut,
            get_window_mode,
            set_window_mode,
            set_window_size,
            minimize_window,
            toggle_maximize_window,
            is_window_maximized,
            list_monitors,
            get_popover_monitor,
            set_popover_monitor,
            get_popover_size,
            set_popover_size,
            get_recording_indicator,
            set_recording_indicator,
            get_ui_zoom,
            set_ui_zoom,
            hide_recording_overlay,
            expand_recording_overlay_to_main,
            sync_recording_hud_state,
            send_recording_hud_action,
            has_native_audio_capture,
            start_native_recording,
            stop_native_recording,
            cancel_native_recording,
            capture_screenshot,
            open_external_url,
            get_remote_window_control,
            set_remote_window_control,
            get_screenshot_notice_state,
            execute_window_action,
        ])
        .run(tauri::generate_context!())
        .expect("error while running VoxLoop desktop application");
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_EXTERNAL_URL_CHARS, ScreenshotMode, WindowMode,
        should_hide_main_window_for_screenshot, validate_external_url,
    };

    #[test]
    fn hides_main_window_for_screenshot_only_when_needed() {
        let hideable_modes = [
            ScreenshotMode::ActiveWindow,
            ScreenshotMode::StrictActiveWindow,
            ScreenshotMode::Region,
        ];
        let non_hideable_modes = [
            ScreenshotMode::CurrentMonitor,
            ScreenshotMode::FullDesktop,
            ScreenshotMode::Clipboard,
        ];

        // Unfocused Floating window must stay mapped (avoids KDE Wayland monitor jump on hide/show).
        for mode in hideable_modes.into_iter().chain(non_hideable_modes) {
            assert!(
                !should_hide_main_window_for_screenshot(mode, WindowMode::Floating, true, false),
                "expected unfocused Floating window NOT to hide for {mode:?}"
            );
        }

        // Focused Floating window hides for ActiveWindow / StrictActiveWindow / Region only.
        for mode in hideable_modes {
            assert!(
                should_hide_main_window_for_screenshot(mode, WindowMode::Floating, true, true),
                "expected focused Floating window to hide for {mode:?}"
            );
        }
        for mode in non_hideable_modes {
            assert!(
                !should_hide_main_window_for_screenshot(mode, WindowMode::Floating, true, true),
                "expected focused Floating window NOT to hide for {mode:?}"
            );
        }

        // Popover window (always-on-top) hides when visible regardless of focus for hideable modes.
        for focused in [false, true] {
            for mode in hideable_modes {
                assert!(
                    should_hide_main_window_for_screenshot(
                        mode,
                        WindowMode::Popover,
                        true,
                        focused
                    ),
                    "expected visible Popover window (focused={focused}) to hide for {mode:?}"
                );
            }
            for mode in non_hideable_modes {
                assert!(
                    !should_hide_main_window_for_screenshot(
                        mode,
                        WindowMode::Popover,
                        true,
                        focused
                    ),
                    "expected visible Popover window (focused={focused}) NOT to hide for {mode:?}"
                );
            }
        }

        // Already-hidden window never needs hide/restore in any mode.
        for window_mode in [WindowMode::Popover, WindowMode::Floating] {
            for focused in [false, true] {
                for mode in hideable_modes.into_iter().chain(non_hideable_modes) {
                    assert!(
                        !should_hide_main_window_for_screenshot(mode, window_mode, false, focused),
                        "expected hidden window NOT to hide for {mode:?} / {window_mode:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn validates_external_http_urls_only() {
        assert_eq!(
            validate_external_url("  https://example.com/path?a=1&b=2#top  ").unwrap(),
            "https://example.com/path?a=1&b=2#top"
        );
        assert_eq!(
            validate_external_url("http://localhost:8080").unwrap(),
            "http://localhost:8080"
        );
        assert_eq!(
            validate_external_url("HTTP://[::1]:8080/ok").unwrap(),
            "HTTP://[::1]:8080/ok"
        );
        for rejected in [
            "",
            "   ",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "ms-msdt:/id",
            "intent://scan/#Intent;scheme=zxing;end",
            "data:text/html,hi",
            "vbscript:msgbox(1)",
            "https://example.com/a b",
            "https://example.com/a\nb",
            "https://example.com/a\rb",
            "https://",
            "http:///no-host",
            "/etc/passwd",
        ] {
            assert!(
                validate_external_url(rejected).is_err(),
                "expected validate_external_url to reject {rejected:?}"
            );
        }
        let too_long = format!("https://example.com/{}", "x".repeat(MAX_EXTERNAL_URL_CHARS));
        assert!(validate_external_url(&too_long).is_err());
    }
}
