pub mod audio;
pub mod config;
pub mod guard;
pub mod hotkey;
pub mod icon;
pub mod monitor;
pub mod screenshot;
pub mod window_control;

pub use audio::{
    IDLE_VU_LEVEL, NATIVE_CAPTURE_SAMPLE_RATE, compute_vu_bars, encode_mono_wav_16k,
};
pub use config::{
    ConfigError, DEFAULT_FLOATING_HEIGHT, DEFAULT_FLOATING_WIDTH, DEFAULT_UI_ZOOM, DesktopConfig,
    HotkeyConfig, LinuxHotkeyBackend, MAX_UI_ZOOM, MIN_FLOATING_HEIGHT, MIN_FLOATING_WIDTH,
    MIN_UI_ZOOM, PopoverSize, RecordingIndicatorMode, UI_ZOOM_STEP, WindowMode, clamp_ui_zoom,
    clamped_floating_size,
};
pub use guard::{
    BlurHideGuard, DEFAULT_BLUR_GUARD_MS, DEFAULT_TRANSITION_SUPPRESS_MS, ToggleAction,
};
pub use hotkey::{
    EVDEV_KEY_F8, EVDEV_KEY_F13, EVDEV_KEY_PAUSE, EVDEV_KEY_RIGHTALT, EVDEV_KEY_RIGHTCTRL,
    EVDEV_KEY_RIGHTSHIFT, EvdevStateMachine, PttKey, PttTransition, WIN_VK_F8, WIN_VK_F13,
    WIN_VK_PAUSE, WIN_VK_RCONTROL, WIN_VK_RMENU, WIN_VK_RSHIFT, WinHookStateMachine,
};
pub use icon::{
    COMPACT_TRAY_SIZE, DEFAULT_TRAY_SIZE, RgbaIcon, TrayIconSpec, render_tray_icon,
    render_tray_spec,
};
pub use monitor::{
    MACOS_MENU_BAR_MIN_HEIGHT_LOGICAL, MACOS_POPOVER_BELOW_TRAY_GAP_LOGICAL,
    MACOS_POPOVER_EDGE_MARGIN_LOGICAL, MonitorInfo, POPOVER_MARGIN_BOTTOM_LOGICAL,
    POPOVER_MARGIN_RIGHT_LOGICAL, compute_macos_popover_below_tray,
    compute_macos_popover_top_right, compute_monitor_bottom_right,
    compute_physical_monitor_bottom_right, compute_popover_position, describe_monitor_positions,
    monitor_at_point, resolve_tray_click_point, select_monitor, sort_monitors_spatially,
};
pub use screenshot::{
    CapturedScreenshot, LinuxScreenshotTool, PNG_MIME, PNG_SIGNATURE, ScreenshotMode, bgra_to_rgba,
    capture_grim_output, capture_screenshot, capture_x11_monitor_region, capture_x11_window_by_id,
    crop_rgba, decode_qimage_raw_to_rgba, dib_to_rgba, encode_base64, encode_rgba_to_png,
    is_all_black_rgba, is_png, linux_capture_tool_order, parse_png_dimensions,
    trim_png_after_iend,
};
pub use window_control::{
    ALLOWLISTED_LAUNCH_COMMANDS, DesktopEntryMeta, DesktopMonitorInfo, DesktopWindowInfo,
    KWIN_CALLBACK_INTERFACE, KWIN_CALLBACK_METHOD, KWIN_CALLBACK_PATH, KwinCallbackPayload,
    KwinCallbackTarget, KwinFocusState, KwinScriptOperation, LaunchPlan, MAX_LAUNCH_APP_CHARS,
    MAX_WINDOW_QUERY_CHARS, WINDOW_ACTION_RESULT_PATH, WINDOW_ACTION_SSE_EVENT, WindowAction,
    WindowActionEvent, WindowActionKind, WindowActionResult, WindowScreenshotTarget,
    X11WindowState, ScreenshotNoticeAnchor, build_kwin_script, classify_screenshot_target,
    compute_screenshot_notice_rect, escape_js_string, is_voxloop_window, match_allowlisted_command,
    match_desktop_entry, match_windows, normalize_x11_window_id, parse_desktop_entry,
    parse_kwin_callback_payload, parse_window_action_event, parse_wmctrl_lx_output,
    parse_xprop_active_window, parse_xprop_wm_state, parse_xrandr_monitors,
    query_explicitly_targets_voxloop, resolve_launch_plan, sanitize_launch_query,
    scan_xdg_desktop_entries, select_best_monitor, select_best_window, select_close_target,
    sort_monitors,
};

/// Event name emitted to the frontend when Push-to-Talk starts.
pub const PTT_START_EVENT: &str = "voxloop:ptt-start";
/// Event name emitted to the frontend when Push-to-Talk stops.
pub const PTT_STOP_EVENT: &str = "voxloop:ptt-stop";
/// Event name emitted to the frontend when the window presentation mode changes.
pub const WINDOW_MODE_CHANGED_EVENT: &str = "voxloop:window-mode-changed";
/// Event name emitted to the `"recording-hud"` overlay window with live recording/STT state.
pub const HUD_STATE_EVENT: &str = "voxloop:hud-state";
/// Event name emitted from the `"recording-hud"` overlay to the `"main"` window for user actions.
pub const HUD_ACTION_EVENT: &str = "voxloop:hud-action";
/// Event name emitted to `"main"` with live native microphone VU bars and elapsed duration.
pub const NATIVE_AUDIO_LEVEL_EVENT: &str = "voxloop:native-audio-level";
/// Event name emitted to the `"screenshot-notice"` overlay window after an agent screenshot.
pub const SCREENSHOT_NOTICE_EVENT: &str = "voxloop:screenshot-notice";
/// Logical width of the transparent `"screenshot-notice"` overlay window (includes shadow clearance).
pub const SCREENSHOT_NOTICE_WIDTH: u32 = 392;
/// Logical height of the transparent `"screenshot-notice"` overlay window (includes fly-in travel and shadow clearance).
pub const SCREENSHOT_NOTICE_HEIGHT: u32 = 124;

/// Payload emitted on [`SCREENSHOT_NOTICE_EVENT`] to show or hide the screenshot notice overlay.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScreenshotNoticePayload {
    pub visible: bool,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub generation: u64,
}
