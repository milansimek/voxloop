//! System tray setup, dynamic RGBA icon updates, multi-monitor placement, and popover window toggling.

use crate::AppState;
#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};
use std::str::FromStr;
use std::time::{Duration, Instant};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use tauri::LogicalPosition;
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, Position as DpiPosition, Rect,
    Size as DpiSize,
};
use tracing::warn;
#[cfg(target_os = "macos")]
use voxloop_desktop_core::{
    MACOS_MENU_BAR_MIN_HEIGHT_LOGICAL, compute_macos_popover_below_tray,
    compute_macos_popover_top_right,
};
#[cfg(target_os = "windows")]
use voxloop_desktop_core::compute_physical_monitor_bottom_right;
#[cfg(test)]
use voxloop_desktop_core::compute_popover_position;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use voxloop_desktop_core::select_monitor;
#[cfg(target_os = "linux")]
use voxloop_desktop_core::compute_monitor_bottom_right;
use voxloop_desktop_core::{
    BlurHideGuard, DEFAULT_TRANSITION_SUPPRESS_MS, DEFAULT_TRAY_SIZE, DEFAULT_UI_ZOOM,
    DesktopConfig, MIN_FLOATING_HEIGHT, MIN_FLOATING_WIDTH, MonitorInfo, PopoverSize,
    RecordingIndicatorMode, ToggleAction, WINDOW_MODE_CHANGED_EVENT, WindowMode, clamp_ui_zoom,
    clamped_floating_size, monitor_at_point, render_tray_icon, resolve_tray_click_point,
    sort_monitors_spatially,
};

#[cfg(target_os = "windows")]
use tauri_plugin_positioner::{Position, WindowExt};

pub const MAIN_WINDOW_LABEL: &str = "main";
pub const RECORDING_HUD_WINDOW_LABEL: &str = "recording-hud";
pub const SCREENSHOT_NOTICE_WINDOW_LABEL: &str = "screenshot-notice";
pub const SCREENSHOT_NOTICE_WINDOW_TITLE: &str = "VoxLoop Screenshot Notice";
pub use voxloop_desktop_core::{SCREENSHOT_NOTICE_HEIGHT, SCREENSHOT_NOTICE_WIDTH};
const RECORDING_HUD_PILL_TITLE: &str = "VoxLoop HUD — Pill";
const RECORDING_HUD_COMPACT_TITLE: &str = "VoxLoop HUD — Compact";

fn recording_hud_title(mode: RecordingIndicatorMode) -> &'static str {
    match mode {
        RecordingIndicatorMode::Compact => RECORDING_HUD_COMPACT_TITLE,
        RecordingIndicatorMode::Pill | RecordingIndicatorMode::Full => RECORDING_HUD_PILL_TITLE,
    }
}

pub const TRAY_ID: &str = "main-tray";
const MENU_OPEN_ID: &str = "open";
const MENU_TOGGLE_MODE_ID: &str = "toggle_mode";
const MENU_QUIT_ID: &str = "quit";

/// Brief delay (ms) between `hide()` and `show()` on Wayland so GTK flushes the
/// `xdg_toplevel` unmap and KWin finishes processing its `Q_NOREPLY` `reconfigure` call.
#[cfg(target_os = "linux")]
const WAYLAND_REMAP_DELAY_MS: u64 = 80;

/// Extracted raw coordinates from a `TrayIconEvent::Click`.
#[derive(Debug, Clone, Copy)]
pub struct TrayClickContext {
    pub pos_x: f64,
    pub pos_y: f64,
    pub rect_x: f64,
    pub rect_y: f64,
    pub rect_w: f64,
    pub rect_h: f64,
}

fn extract_tray_click(position: PhysicalPosition<f64>, rect: Rect) -> TrayClickContext {
    let (rect_x, rect_y) = match rect.position {
        DpiPosition::Physical(p) => (p.x as f64, p.y as f64),
        DpiPosition::Logical(p) => (p.x, p.y),
    };
    let (rect_w, rect_h) = match rect.size {
        DpiSize::Physical(s) => (s.width as f64, s.height as f64),
        DpiSize::Logical(s) => (s.width, s.height),
    };
    TrayClickContext {
        pos_x: position.x,
        pos_y: position.y,
        rect_x,
        rect_y,
        rect_w,
        rect_h,
    }
}

/// Mutable tray presentation, window mode, popover placement/size, recording overlay, and blur-hide race guard state.
pub struct TrayState {
    pub unread_count: usize,
    pub recording: bool,
    pub dnd: bool,
    pub window_mode: WindowMode,
    pub popover_monitor: Option<String>,
    pub popover_size: PopoverSize,
    pub recording_indicator: RecordingIndicatorMode,
    pub ui_zoom: f64,
    pub remote_window_control: bool,
    pub blur_guard: BlurHideGuard,
    pub remap_generation: u64,
    pub hud_show_generation: u64,
    pub last_tray_monitor: Option<String>,
    pub hud_active_mode: Option<RecordingIndicatorMode>,
    #[cfg(target_os = "linux")]
    pub last_kwin_popover_monitor: Option<String>,
    #[cfg(target_os = "linux")]
    pub last_kwin_hud_monitor: Option<(String, i32, i32, i32, i32)>,
    #[cfg(target_os = "linux")]
    pub last_kwin_hud_pref: Option<Option<String>>,
    #[cfg(target_os = "linux")]
    pub hud_sync_in_flight: Option<(Option<String>, RecordingIndicatorMode)>,
}

impl TrayState {
    pub fn new(desktop_cfg: DesktopConfig) -> Self {
        Self {
            unread_count: 0,
            recording: false,
            dnd: false,
            window_mode: desktop_cfg.mode,
            #[cfg(target_os = "linux")]
            last_kwin_popover_monitor: desktop_cfg.popover_monitor.clone(),
            #[cfg(target_os = "linux")]
            last_kwin_hud_monitor: None,
            #[cfg(target_os = "linux")]
            last_kwin_hud_pref: None,
            #[cfg(target_os = "linux")]
            hud_sync_in_flight: None,
            popover_monitor: desktop_cfg.popover_monitor,
            popover_size: desktop_cfg.popover_size,
            recording_indicator: desktop_cfg.recording_indicator,
            ui_zoom: clamp_ui_zoom(desktop_cfg.ui_zoom),
            remote_window_control: desktop_cfg.remote_window_control,
            blur_guard: BlurHideGuard::new(),
            remap_generation: 0,
            hud_show_generation: 0,
            last_tray_monitor: None,
            hud_active_mode: None,
        }
    }

    pub fn desktop_config(&self) -> DesktopConfig {
        DesktopConfig {
            mode: self.window_mode,
            popover_monitor: self.popover_monitor.clone(),
            popover_size: self.popover_size,
            recording_indicator: self.recording_indicator,
            ui_zoom: self.ui_zoom,
            remote_window_control: self.remote_window_control,
        }
    }

    pub fn bump_remap_generation(&mut self) -> u64 {
        self.remap_generation = self.remap_generation.wrapping_add(1);
        self.remap_generation
    }

    pub fn bump_hud_show_generation(&mut self) -> u64 {
        self.hud_show_generation = self.hud_show_generation.wrapping_add(1);
        self.hud_show_generation
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn is_wayland_session() -> bool {
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
        return true;
    }
    std::env::var("XDG_SESSION_TYPE")
        .map(|v| v.eq_ignore_ascii_case("wayland"))
        .unwrap_or(false)
}

pub(crate) async fn run_on_main_thread_async<R, F>(app: &AppHandle, f: F) -> Option<R>
where
    R: Send + 'static,
    F: FnOnce() -> R + Send + 'static,
{
    let (tx, mut rx) = tauri::async_runtime::channel::<R>(1);
    if let Err(err) = app.run_on_main_thread(move || {
        let _ = tx.try_send(f());
    }) {
        warn!("Failed to dispatch UI work to main thread: {err}");
        return None;
    }
    rx.recv().await
}

#[cfg(any(target_os = "linux", test))]
fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(any(target_os = "linux", test))]
fn parse_kscreen_doctor_output(raw: &str) -> Vec<MonitorInfo> {
    struct Current {
        name: String,
        enabled: bool,
        is_primary: bool,
        geom: Option<(i32, i32, i32, i32)>,
        scale: f64,
    }

    let flush = |cur: Option<Current>, out: &mut Vec<MonitorInfo>| {
        let Some(c) = cur else {
            return;
        };
        if !c.enabled || c.name.is_empty() {
            return;
        }
        let Some((x, y, w, h)) = c.geom else {
            return;
        };
        if w <= 0 || h <= 0 {
            return;
        }
        let scale = if c.scale > 0.0 { c.scale } else { 1.0 };
        let width = (w as f64 / scale).round() as i32;
        let height = (h as f64 / scale).round() as i32;
        out.push(MonitorInfo {
            name: c.name,
            x,
            y,
            width,
            height,
            scale,
            is_primary: c.is_primary,
        });
    };

    let cleaned = strip_ansi(raw);
    let mut monitors = Vec::new();
    let mut current: Option<Current> = None;

    for line in cleaned.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Output:") {
            flush(current.take(), &mut monitors);
            let mut parts = trimmed.split_whitespace();
            let _label = parts.next();
            let _id = parts.next();
            if let Some(name) = parts.next() {
                current = Some(Current {
                    name: name.to_string(),
                    enabled: false,
                    is_primary: false,
                    geom: None,
                    scale: 1.0,
                });
            }
            continue;
        }

        let Some(cur) = current.as_mut() else {
            continue;
        };

        if trimmed == "enabled" {
            cur.enabled = true;
        } else if trimmed == "priority 1" || trimmed.starts_with("priority 1 ") {
            cur.is_primary = true;
        } else if let Some(rest) = trimmed.strip_prefix("Geometry:") {
            let mut parts = rest.split_whitespace();
            if let (Some(xy), Some(wh)) = (parts.next(), parts.next()) {
                let xy_parts: Vec<&str> = xy.split(',').collect();
                let wh_parts: Vec<&str> = wh.split('x').collect();
                if xy_parts.len() == 2 && wh_parts.len() == 2 {
                    if let (Ok(x), Ok(y), Ok(w), Ok(h)) = (
                        xy_parts[0].parse::<i32>(),
                        xy_parts[1].parse::<i32>(),
                        wh_parts[0].parse::<i32>(),
                        wh_parts[1].parse::<i32>(),
                    ) {
                        cur.geom = Some((x, y, w, h));
                    }
                }
            }
        } else if let Some(rest) = trimmed.strip_prefix("Scale:") {
            if let Some(val_str) = rest.split_whitespace().next() {
                if let Ok(sc) = val_str.parse::<f64>() {
                    if sc > 0.0 {
                        cur.scale = sc;
                    }
                }
            }
        }
    }

    flush(current.take(), &mut monitors);
    monitors
}

#[cfg(target_os = "linux")]
fn enumerate_monitors_kscreen() -> Vec<MonitorInfo> {
    let Ok(output) = Command::new("kscreen-doctor")
        .arg("-o")
        .stdin(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_kscreen_doctor_output(&stdout)
}

fn enumerate_monitors_tauri(app: &AppHandle) -> Vec<MonitorInfo> {
    let Some(window) = app.get_webview_window("main") else {
        return Vec::new();
    };
    let primary = window.primary_monitor().ok().flatten();
    let Ok(available) = window.available_monitors() else {
        return Vec::new();
    };

    available
        .into_iter()
        .enumerate()
        .map(|(idx, monitor)| {
            let scale = if monitor.scale_factor() > 0.0 {
                monitor.scale_factor()
            } else {
                1.0
            };
            let pos = monitor.position();
            let size = monitor.size();
            let is_primary = primary.as_ref().is_some_and(|p| {
                p.name() == monitor.name()
                    && p.position() == monitor.position()
                    && p.size() == monitor.size()
            });
            let name = monitor
                .name()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Monitor {}", idx + 1));

            MonitorInfo {
                name,
                x: (pos.x as f64 / scale).round() as i32,
                y: (pos.y as f64 / scale).round() as i32,
                width: (size.width as f64 / scale).round() as i32,
                height: (size.height as f64 / scale).round() as i32,
                scale,
                is_primary,
            }
        })
        .collect()
}

/// Enumerate active monitors in logical coordinates, sorted in physical desk order
/// (rows top-to-bottom, left-to-right within each row).
pub fn enumerate_monitors(app: &AppHandle) -> Vec<MonitorInfo> {
    let mut monitors = {
        #[cfg(target_os = "linux")]
        {
            let kscreen = enumerate_monitors_kscreen();
            if !kscreen.is_empty() {
                kscreen
            } else {
                enumerate_monitors_tauri(app)
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            enumerate_monitors_tauri(app)
        }
    };
    sort_monitors_spatially(&mut monitors);
    monitors
}

/// Resolve which monitor received a tray click event, returning `None` when coordinates are
/// missing or match the KDE Wayland SNI `(0, 0)` sentinel.
fn resolve_clicked_monitor(app: &AppHandle, click: &TrayClickContext) -> Option<MonitorInfo> {
    let (cx, cy) = resolve_tray_click_point(
        click.pos_x,
        click.pos_y,
        click.rect_x,
        click.rect_y,
        click.rect_w,
        click.rect_h,
    )?;

    #[cfg(target_os = "windows")]
    {
        let monitors = enumerate_monitors_windows_physical(app);
        let idx = monitor_at_point(&monitors, cx, cy)?;
        return monitors.into_iter().nth(idx);
    }

    #[cfg(target_os = "macos")]
    {
        let monitors = enumerate_monitors(app);
        // On macOS, tray-icon reports physical coordinates scaled by the clicked screen's
        // backingScaleFactor (2x Retina menu bar icons are ~44-76px tall vs ~22-28px at 1x).
        if click.rect_h > 0.0 {
            let scale_hint = if click.rect_h >= 36.0 { 2.0 } else { 1.0 };
            if let Some(idx) = monitor_at_point(&monitors, cx / scale_hint, cy / scale_hint) {
                return monitors.into_iter().nth(idx);
            }
        }
        let idx = monitor_at_point(&monitors, cx, cy)?;
        return monitors.into_iter().nth(idx);
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let monitors = enumerate_monitors(app);
        let idx = monitor_at_point(&monitors, cx, cy)?;
        monitors.into_iter().nth(idx)
    }
}

#[cfg(target_os = "linux")]
fn has_kwriteconfig6() -> Result<bool, String> {
    match Command::new("kwriteconfig6")
        .arg("--help")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(format!("failed checking kwriteconfig6: {err}")),
    }
}

#[cfg(target_os = "linux")]
fn kwin_rules_rc_path() -> Result<std::path::PathBuf, String> {
    let config_dir = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config"))
        })
        .ok_or_else(|| "could not determine XDG config directory for kwinrulesrc".to_string())?;
    Ok(config_dir.join("kwinrulesrc"))
}

#[cfg(target_os = "linux")]
fn register_kde_kwin_rule_group(kwin_rc: &std::path::Path, rule_group: &str) -> Result<(), String> {
    let existing_rules = Command::new("kreadconfig6")
        .arg("--file")
        .arg(kwin_rc)
        .args(["--group", "General", "--key", "rules"])
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();

    let mut rules: Vec<String> = existing_rules
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect();

    let before = rules.clone();
    if !rules.iter().any(|r| r == rule_group) {
        rules.push(rule_group.to_string());
    }

    if rules != before {
        let new_rules = rules.join(",");
        let count = rules.len().to_string();

        for (key, value) in [("rules", new_rules.as_str()), ("count", count.as_str())] {
            let status = Command::new("kwriteconfig6")
                .arg("--file")
                .arg(kwin_rc)
                .args(["--group", "General", "--key", key, value])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .status()
                .map_err(|e| format!("failed updating kwinrulesrc General.{key}: {e}"))?;
            if !status.success() {
                return Err(format!(
                    "kwriteconfig6 failed updating General.{key} with {status}"
                ));
            }
        }
    }

    Ok(())
}

/// Write a KDE Plasma 6 KWin Window Rule (`~/.config/kwinrulesrc`) matching exact window `title`
/// (`titlematch=1`). When `accept_focus` is `false`, forces KWin not to grant or steal focus
/// (`acceptfocus=false`, `fsplevel=4`) for passive overlays like the Recording HUD.
/// Call `reconfigure_kde_kwin` after updating one or more rules.
/// No-op cleanly on non-KDE desktops. Returns `Ok(true)` if `kwriteconfig6` was available.
#[cfg(target_os = "linux")]
fn write_kde_kwin_window_rule(
    rule_group: &str,
    description: &str,
    title: &str,
    pos_x: i32,
    pos_y: i32,
    width: u32,
    height: u32,
    accept_focus: bool,
) -> Result<bool, String> {
    if !has_kwriteconfig6()? {
        return Ok(false);
    }

    let kwin_rc = kwin_rules_rc_path()?;

    let size_val = format!("{width},{height}");
    let pos_val = format!("{pos_x},{pos_y}");
    let fsplevel = if accept_focus { "0" } else { "4" };
    let mut entries: Vec<(&str, &str)> = vec![
        ("Description", description),
        ("wmclass", "voxloop-desktop"),
        ("wmclassmatch", "2"),
        ("wmclasscomplete", "false"),
        ("title", title),
        ("titlematch", "1"),
        ("above", "true"),
        ("aboverule", "2"),
        ("skiptaskbar", "true"),
        ("skiptaskbarrule", "2"),
        ("skippager", "true"),
        ("skippagerrule", "2"),
        ("skipswitcher", "true"),
        ("skipswitcherrule", "2"),
        ("noborder", "true"),
        ("noborderrule", "2"),
        ("size", &size_val),
        ("sizerule", "2"),
        ("position", &pos_val),
        ("positionrule", "2"),
        ("ignoregeometry", "true"),
        ("ignoregeometryrule", "2"),
        ("fsplevel", fsplevel),
        ("fsplevelrule", "2"),
        ("desktops", r"\0"),
        ("desktopsrule", "2"),
    ];
    if !accept_focus {
        entries.push(("acceptfocus", "false"));
        entries.push(("acceptfocusrule", "2"));
    }

    for (key, value) in entries {
        let status = Command::new("kwriteconfig6")
            .arg("--file")
            .arg(&kwin_rc)
            .args(["--group", rule_group, "--key", key, value])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .status()
            .map_err(|e| format!("failed running kwriteconfig6 for {key}: {e}"))?;
        if !status.success() {
            return Err(format!("kwriteconfig6 failed for key '{key}' with {status}"));
        }
    }

    if accept_focus {
        for key in ["acceptfocus", "acceptfocusrule"] {
            let status = Command::new("kwriteconfig6")
                .arg("--file")
                .arg(&kwin_rc)
                .args(["--group", rule_group, "--key", key, "--delete"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .status()
                .map_err(|e| format!("failed deleting {key} with kwriteconfig6: {e}"))?;
            if !status.success() {
                return Err(format!(
                    "kwriteconfig6 failed deleting key '{key}' with {status}"
                ));
            }
        }
    }

    register_kde_kwin_rule_group(&kwin_rc, rule_group)?;
    Ok(true)
}

/// Write a permanent KDE Plasma 6 KWin Window Rule for `"screenshot-notice"` containing ONLY
/// non-geometry flags (no `position`, `size`, or `ignoregeometry`), so transient KWin scripts
/// can position the bubble freely at any `(x, y)` on any monitor while guaranteeing it never
/// steals focus, stays above all windows, appears on all desktops, and stays out of taskbar,
/// pager, and window switcher. No-op cleanly on non-KDE desktops.
#[cfg(target_os = "linux")]
pub fn sync_kde_kwin_screenshot_notice_rule() -> Result<bool, String> {
    if !has_kwriteconfig6()? {
        return Ok(false);
    }

    let kwin_rc = kwin_rules_rc_path()?;
    let rule_group = "voxloop-screenshot-notice";

    let entries: &[(&str, &str)] = &[
        ("Description", "VoxLoop Screenshot Notice"),
        ("wmclass", "voxloop-desktop"),
        ("wmclassmatch", "2"),
        ("wmclasscomplete", "false"),
        ("title", SCREENSHOT_NOTICE_WINDOW_TITLE),
        ("titlematch", "1"),
        ("acceptfocus", "false"),
        ("acceptfocusrule", "2"),
        ("fsplevel", "4"),
        ("fsplevelrule", "2"),
        ("above", "true"),
        ("aboverule", "2"),
        ("skiptaskbar", "true"),
        ("skiptaskbarrule", "2"),
        ("skippager", "true"),
        ("skippagerrule", "2"),
        ("skipswitcher", "true"),
        ("skipswitcherrule", "2"),
        ("noborder", "true"),
        ("noborderrule", "2"),
        ("desktops", r"\0"),
        ("desktopsrule", "2"),
    ];

    for &(key, value) in entries {
        let status = Command::new("kwriteconfig6")
            .arg("--file")
            .arg(&kwin_rc)
            .args(["--group", rule_group, "--key", key, value])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .status()
            .map_err(|e| format!("failed running kwriteconfig6 for {key}: {e}"))?;
        if !status.success() {
            return Err(format!("kwriteconfig6 failed for key '{key}' with {status}"));
        }
    }

    register_kde_kwin_rule_group(&kwin_rc, rule_group)?;
    reconfigure_kde_kwin();
    Ok(true)
}

#[cfg(target_os = "linux")]
fn reconfigure_kde_kwin() {
    // Best-effort live KWin reconfigure (note: Q_NOREPLY on KWin D-Bus).
    let _ = Command::new("qdbus6")
        .args(["org.kde.KWin", "/KWin", "reconfigure"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Compute and apply the KDE KWin popover rule (`title="VoxLoop"`, `titlematch=1`)
/// for the given preferred monitor, size preset, and UI zoom factor.
#[cfg(target_os = "linux")]
pub fn sync_kde_kwin_popover_rule(
    app: &AppHandle,
    preferred: Option<&str>,
    size: PopoverSize,
    ui_zoom: f64,
) -> Result<(), String> {
    let monitors = enumerate_monitors(app);
    let Some(chosen) = select_monitor(&monitors, preferred) else {
        return Ok(());
    };
    let monitor_logical = (chosen.width > 0 && chosen.height > 0)
        .then_some((chosen.width as u32, chosen.height as u32));
    let (w, h) = size.scaled_dimensions(ui_zoom, monitor_logical);
    let (pos_x, pos_y) = compute_monitor_bottom_right(chosen, w, h);
    let chosen_name = chosen.name.clone();
    if write_kde_kwin_window_rule(
        "voxloop-popover",
        "VoxLoop Popover",
        "VoxLoop",
        pos_x,
        pos_y,
        w,
        h,
        true,
    )? {
        reconfigure_kde_kwin();
    }
    if let Ok(mut tray_state) = app.state::<AppState>().tray.lock() {
        tray_state.last_kwin_popover_monitor = Some(chosen_name);
    }
    Ok(())
}

/// Compute and apply distinct KDE KWin rules for both `"recording-hud"` overlay sizes
/// (`"VoxLoop HUD — Pill"` `244×44` and `"VoxLoop HUD — Compact"` `372×154`) anchored at
/// the same bottom-right spot as `"voxloop-popover"`. Having separate rules per mode eliminates
/// `qdbus6 reconfigure` races when switching between Pill and Compact.
/// Returns `Ok(true)` if KWin was reconfigured, or `Ok(false)` when cached monitor geometry matched.
#[cfg(target_os = "linux")]
pub fn sync_kde_kwin_hud_rules(
    app: &AppHandle,
    preferred: Option<&str>,
) -> Result<bool, String> {
    let monitors = enumerate_monitors(app);
    let Some(chosen) = select_monitor(&monitors, preferred) else {
        return Ok(false);
    };
    let geom = (
        chosen.name.clone(),
        chosen.x,
        chosen.y,
        chosen.width,
        chosen.height,
    );
    let pref_owned = preferred.map(ToString::to_string);

    if let Ok(mut tray_state) = app.state::<AppState>().tray.lock() {
        if tray_state.last_kwin_hud_monitor.as_ref() == Some(&geom) {
            tray_state.last_kwin_hud_pref = Some(pref_owned);
            return Ok(false);
        }
    }

    let (pill_w, pill_h) = RecordingIndicatorMode::Pill
        .overlay_dimensions()
        .unwrap_or((244, 44));
    let (pill_x, pill_y) = compute_monitor_bottom_right(chosen, pill_w, pill_h);

    let (compact_w, compact_h) = RecordingIndicatorMode::Compact
        .overlay_dimensions()
        .unwrap_or((372, 154));
    let (compact_x, compact_y) = compute_monitor_bottom_right(chosen, compact_w, compact_h);

    let mut wrote = write_kde_kwin_window_rule(
        "voxloop-hud-pill",
        "VoxLoop Recording HUD (Pill)",
        RECORDING_HUD_PILL_TITLE,
        pill_x,
        pill_y,
        pill_w,
        pill_h,
        false,
    )?;
    if wrote {
        wrote = write_kde_kwin_window_rule(
            "voxloop-hud-compact",
            "VoxLoop Recording HUD (Compact)",
            RECORDING_HUD_COMPACT_TITLE,
            compact_x,
            compact_y,
            compact_w,
            compact_h,
            false,
        )?;
    }

    if wrote {
        reconfigure_kde_kwin();
    }

    if let Ok(mut tray_state) = app.state::<AppState>().tray.lock() {
        tray_state.last_kwin_hud_monitor = Some(geom);
        tray_state.last_kwin_hud_pref = Some(pref_owned);
    }
    Ok(wrote)
}

#[cfg(target_os = "linux")]
fn position_window_on_monitor_x11(
    window: &tauri::WebviewWindow,
    app: &AppHandle,
    preferred: Option<&str>,
    win_w: u32,
    win_h: u32,
) {
    let monitors = enumerate_monitors(app);
    if let Some(chosen) = select_monitor(&monitors, preferred) {
        let (px, py) = compute_monitor_bottom_right(chosen, win_w, win_h);
        if let Err(err) = window.set_position(LogicalPosition::new(px as f64, py as f64)) {
            warn!("Failed to position window on X11 monitor '{}': {err}", chosen.name);
        }
    }
}

#[cfg(target_os = "macos")]
fn position_window_on_monitor_macos(
    window: &tauri::WebviewWindow,
    app: &AppHandle,
    clicked_monitor: Option<&MonitorInfo>,
    preferred: Option<&str>,
    click: Option<&TrayClickContext>,
    win_w: u32,
    win_h: u32,
) {
    let monitors = enumerate_monitors(app);
    let chosen = clicked_monitor.or_else(|| select_monitor(&monitors, preferred));
    let Some(chosen) = chosen else {
        return;
    };

    let scale = if chosen.scale > 0.0 && chosen.scale.is_finite() {
        chosen.scale
    } else {
        1.0
    };

    let (px, py) = if let Some(c) = click {
        if let Some((cx, cy)) =
            resolve_tray_click_point(c.pos_x, c.pos_y, c.rect_x, c.rect_y, c.rect_w, c.rect_h)
        {
            let tray_center_x_logical = cx / scale;
            let tray_bottom_y_logical = if c.rect_h > 0.0 && c.rect_y.is_finite() {
                (c.rect_y + c.rect_h) / scale
            } else {
                (cy / scale).max((chosen.y + MACOS_MENU_BAR_MIN_HEIGHT_LOGICAL) as f64)
            };
            compute_macos_popover_below_tray(
                chosen,
                tray_center_x_logical,
                tray_bottom_y_logical,
                win_w,
                win_h,
            )
        } else {
            compute_macos_popover_top_right(chosen, win_w, win_h)
        }
    } else {
        compute_macos_popover_top_right(chosen, win_w, win_h)
    };

    if let Err(err) = window.set_position(LogicalPosition::new(px as f64, py as f64)) {
        warn!(
            "Failed to position window on macOS monitor '{}': {err}",
            chosen.name
        );
    }
}

#[cfg(target_os = "macos")]
fn position_hud_window_macos(
    window: &tauri::WebviewWindow,
    app: &AppHandle,
    preferred: Option<&str>,
    win_w: u32,
    win_h: u32,
) {
    let monitors = enumerate_monitors(app);
    if let Some(chosen) = select_monitor(&monitors, preferred) {
        let (px, py) = compute_macos_popover_top_right(chosen, win_w, win_h);
        if let Err(err) = window.set_position(LogicalPosition::new(px as f64, py as f64)) {
            warn!(
                "Failed to position HUD on macOS monitor '{}': {err}",
                chosen.name
            );
        }
    }
}

#[cfg(target_os = "windows")]
fn enumerate_monitors_windows_physical(app: &AppHandle) -> Vec<MonitorInfo> {
    let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        return Vec::new();
    };
    let primary = window.primary_monitor().ok().flatten();
    let Ok(available) = window.available_monitors() else {
        return Vec::new();
    };
    available
        .into_iter()
        .enumerate()
        .map(|(idx, monitor)| {
            let pos = monitor.position();
            let size = monitor.size();
            let is_primary = primary.as_ref().is_some_and(|p| {
                p.name() == monitor.name()
                    && p.position() == monitor.position()
                    && p.size() == monitor.size()
            });
            let name = monitor
                .name()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Monitor {}", idx + 1));
            MonitorInfo {
                name,
                x: pos.x,
                y: pos.y,
                width: size.width as i32,
                height: size.height as i32,
                scale: 1.0,
                is_primary,
            }
        })
        .collect()
}

#[cfg(target_os = "windows")]
fn find_tauri_monitor_for_name(
    window: &tauri::WebviewWindow,
    preferred: Option<&str>,
) -> Option<tauri::Monitor> {
    let primary = window.primary_monitor().ok().flatten();
    let available = window.available_monitors().ok().unwrap_or_default();

    let pref = preferred.map(str::trim).filter(|p| !p.is_empty());
    if let Some(pref) = pref {
        let matched = available
            .iter()
            .enumerate()
            .find(|(idx, m)| {
                let name = m
                    .name()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("Monitor {}", idx + 1));
                name == pref
            })
            .or_else(|| {
                available.iter().enumerate().find(|(idx, m)| {
                    let name = m
                        .name()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| format!("Monitor {}", idx + 1));
                    name.eq_ignore_ascii_case(pref)
                })
            })
            .map(|(_, m)| m.clone());
        if matched.is_some() {
            return matched;
        }
    }

    primary.or_else(|| available.into_iter().next())
}

#[cfg(target_os = "windows")]
fn position_window_on_monitor_windows(
    window: &tauri::WebviewWindow,
    preferred: Option<&str>,
    win_logical_w: u32,
    win_logical_h: u32,
    allow_tray_center_fallback: bool,
) {
    if preferred.is_none() && allow_tray_center_fallback {
        if window.move_window_constrained(Position::TrayCenter).is_ok() {
            return;
        }
    }

    if let Some(monitor) = find_tauri_monitor_for_name(window, preferred) {
        let pos = monitor.position();
        let size = monitor.size();
        let scale = monitor.scale_factor();
        let (px, py) = compute_physical_monitor_bottom_right(
            pos.x,
            pos.y,
            size.width,
            size.height,
            scale,
            win_logical_w,
            win_logical_h,
        );
        if let Err(err) = window.set_position(PhysicalPosition::new(px, py)) {
            warn!("Failed to position window on monitor: {err}");
        }
    } else if let Err(err) = window.move_window_constrained(Position::TrayCenter) {
        warn!("Failed to position window at TrayCenter: {err}");
    }
}

#[cfg(target_os = "windows")]
fn position_hud_window_windows(
    window: &tauri::WebviewWindow,
    preferred: Option<&str>,
    win_logical_w: u32,
    win_logical_h: u32,
) {
    if let Some(monitor) = find_tauri_monitor_for_name(window, preferred) {
        let pos = monitor.position();
        let size = monitor.size();
        let scale = monitor.scale_factor();
        let (px, py) = compute_physical_monitor_bottom_right(
            pos.x,
            pos.y,
            size.width,
            size.height,
            scale,
            win_logical_w,
            win_logical_h,
        );
        if let Err(err) = window.set_position(PhysicalPosition::new(px, py)) {
            warn!("Failed to position HUD on Windows monitor: {err}");
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
fn current_logical_window_size(
    window: &tauri::WebviewWindow,
    fallback: PopoverSize,
    ui_zoom: f64,
    preferred: Option<&str>,
) -> (u32, u32) {
    let scale = window.scale_factor().unwrap_or(1.0);
    let eff_scale = if scale > 0.0 && scale.is_finite() {
        scale
    } else {
        1.0
    };
    if let Ok(outer) = window.outer_size() {
        let w = (outer.width as f64 / eff_scale).round() as u32;
        let h = (outer.height as f64 / eff_scale).round() as u32;
        if w > 0 && h > 0 {
            return (w, h);
        }
    }
    fallback.scaled_dimensions(ui_zoom, current_monitor_logical_size(window, preferred))
}

fn monitor_logical_dimensions(monitor: &tauri::Monitor) -> Option<(u32, u32)> {
    let scale = monitor.scale_factor();
    let eff_scale = if scale > 0.0 && scale.is_finite() {
        scale
    } else {
        1.0
    };
    let size = monitor.size();
    let w = (size.width as f64 / eff_scale).round() as u32;
    let h = (size.height as f64 / eff_scale).round() as u32;
    (w > 0 && h > 0).then_some((w, h))
}

fn find_preferred_tauri_monitor(
    window: &tauri::WebviewWindow,
    preferred: Option<&str>,
) -> Option<tauri::Monitor> {
    let pref = preferred.map(str::trim).filter(|p| !p.is_empty())?;
    window.available_monitors().ok().and_then(|list| {
        list.into_iter()
            .find(|m| m.name().is_some_and(|n| n.trim().eq_ignore_ascii_case(pref)))
    })
}

fn current_monitor_logical_size(
    window: &tauri::WebviewWindow,
    preferred: Option<&str>,
) -> Option<(u32, u32)> {
    let monitor = window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| find_preferred_tauri_monitor(window, preferred))
        .or_else(|| window.primary_monitor().ok().flatten())
        .or_else(|| {
            window
                .available_monitors()
                .ok()
                .and_then(|mut list| list.drain(..).next())
        })?;
    monitor_logical_dimensions(&monitor)
}

fn preferred_monitor_logical_size(
    window: &tauri::WebviewWindow,
    preferred: Option<&str>,
) -> Option<(u32, u32)> {
    let monitor = find_preferred_tauri_monitor(window, preferred)
        .or_else(|| window.current_monitor().ok().flatten())
        .or_else(|| window.primary_monitor().ok().flatten())
        .or_else(|| {
            window
                .available_monitors()
                .ok()
                .and_then(|mut list| list.drain(..).next())
        })?;
    monitor_logical_dimensions(&monitor)
}

/// Immediately resize the main window in `Floating` mode to match a new `ui_zoom` factor.
pub async fn resize_floating_window_for_zoom(app: &AppHandle, ui_zoom: f64) {
    let popover_monitor = app
        .state::<AppState>()
        .tray
        .lock()
        .ok()
        .and_then(|t| t.popover_monitor.clone());

    let app_resize = app.clone();
    let _ = run_on_main_thread_async(app, move || {
        let Some(window) = app_resize.get_webview_window(MAIN_WINDOW_LABEL) else {
            return;
        };
        let monitor_logical = current_monitor_logical_size(&window, popover_monitor.as_deref());
        let (w, h) = clamped_floating_size(monitor_logical, ui_zoom);
        let _ = window.set_resizable(true);
        let _ = window.set_size(LogicalSize::new(w as f64, h as f64));
    })
    .await;
}

/// Immediately apply updated monitor/size geometry while keeping the window open and focused.
///
/// - On **KDE Wayland** (`Popover` mode): arms hard blur-hide suppression, unmaps briefly (80 ms)
///   off the main thread so GTK flushes the unmap and KWin finishes reloading `kwinrulesrc`, then
///   remaps & refocuses on the chosen monitor while keeping blur-hide suppressed across focus bounces.
/// - On **Linux X11** and **Windows 10**: moves and resizes in-place without hiding (zero flicker)
///   with transition blur suppression armed so cross-monitor focus blips never close the window.
///   When `move_floating` is `true`, a visible `Floating` window also moves onto the chosen monitor.
pub async fn refresh_popover_geometry(app: &AppHandle, move_floating: bool) {
    let (window_mode, popover_monitor, popover_size, ui_zoom, remap_gen) = {
        let state = app.state::<AppState>();
        match state.tray.lock() {
            Ok(mut tray_state) => {
                tray_state.blur_guard.suppress_for_transition(
                    Duration::from_millis(DEFAULT_TRANSITION_SUPPRESS_MS),
                    Instant::now(),
                );
                let generation = tray_state.bump_remap_generation();
                (
                    tray_state.window_mode,
                    tray_state.popover_monitor.clone(),
                    tray_state.popover_size,
                    tray_state.ui_zoom,
                    generation,
                )
            }
            Err(_) => return,
        }
    };

    if window_mode == WindowMode::Floating {
        if !move_floating {
            return;
        }
        #[cfg(target_os = "linux")]
        if is_wayland_session() {
            // Wayland forbids client-side positioning and floating windows stay freely draggable.
            return;
        }
        let app_clone = app.clone();
        let _ = run_on_main_thread_async(app, move || {
            let Some(window) = app_clone.get_webview_window("main") else {
                return;
            };
            if !window.is_visible().unwrap_or(false) {
                return;
            }
            #[cfg(target_os = "linux")]
            {
                let (w, h) = current_logical_window_size(
                    &window,
                    popover_size,
                    ui_zoom,
                    popover_monitor.as_deref(),
                );
                position_window_on_monitor_x11(&window, &app_clone, popover_monitor.as_deref(), w, h);
                let _ = window.show();
                let _ = window.set_focus();
            }
            #[cfg(target_os = "windows")]
            {
                let (w, h) = current_logical_window_size(
                    &window,
                    popover_size,
                    ui_zoom,
                    popover_monitor.as_deref(),
                );
                position_window_on_monitor_windows(
                    &window,
                    popover_monitor.as_deref(),
                    w,
                    h,
                    false,
                );
                let _ = window.show();
                let _ = window.set_focus();
            }
            #[cfg(target_os = "macos")]
            {
                let (w, h) = current_logical_window_size(
                    &window,
                    popover_size,
                    ui_zoom,
                    popover_monitor.as_deref(),
                );
                position_window_on_monitor_macos(
                    &window,
                    &app_clone,
                    None,
                    popover_monitor.as_deref(),
                    None,
                    w,
                    h,
                );
                let _ = window.show();
                let _ = window.set_focus();
            }
            #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
            let _ = (&popover_monitor, popover_size, ui_zoom);
        })
        .await;
        return;
    }

    #[cfg(target_os = "linux")]
    if is_wayland_session() {
        let app_hide = app.clone();
        let monitor_hide = popover_monitor.clone();
        let (was_visible, w, h) = run_on_main_thread_async(app, move || {
            let Some(window) = app_hide.get_webview_window("main") else {
                let (w, h) = popover_size.scaled_dimensions(ui_zoom, None);
                return (false, w, h);
            };
            let (w, h) = popover_size.scaled_dimensions(
                ui_zoom,
                preferred_monitor_logical_size(&window, monitor_hide.as_deref()),
            );
            let visible = window.is_visible().unwrap_or(false);
            if visible {
                suppress_blur_for_transition(
                    &app_hide,
                    Duration::from_millis(DEFAULT_TRANSITION_SUPPRESS_MS),
                );
                let _ = window.hide();
            } else {
                let _ = window.set_size(LogicalSize::new(w as f64, h as f64));
            }
            (visible, w, h)
        })
        .await
        .unwrap_or_else(|| {
            let (w, h) = popover_size.scaled_dimensions(ui_zoom, None);
            (false, w, h)
        });

        if !was_visible {
            return;
        }

        tokio::time::sleep(Duration::from_millis(WAYLAND_REMAP_DELAY_MS)).await;

        let app_show = app.clone();
        let _ = run_on_main_thread_async(app, move || {
            let still_current = app_show
                .state::<AppState>()
                .tray
                .lock()
                .map(|mut tray_state| {
                    if tray_state.remap_generation != remap_gen
                        || tray_state.window_mode != WindowMode::Popover
                    {
                        return false;
                    }
                    tray_state.blur_guard.suppress_for_transition(
                        Duration::from_millis(DEFAULT_TRANSITION_SUPPRESS_MS),
                        Instant::now(),
                    );
                    true
                })
                .unwrap_or(false);

            if !still_current {
                return;
            }

            if let Some(window) = app_show.get_webview_window("main") {
                let _ = window.set_size(LogicalSize::new(w as f64, h as f64));
                let _ = window.show();
                let _ = window.set_focus();
            }
        })
        .await;
        return;
    }

    // Linux X11, Windows 10, and other platforms: move and resize in-place without hiding.
    let app_move = app.clone();
    let _ = run_on_main_thread_async(app, move || {
        let Some(window) = app_move.get_webview_window("main") else {
            return;
        };
        let (w, h) = popover_size.scaled_dimensions(
            ui_zoom,
            preferred_monitor_logical_size(&window, popover_monitor.as_deref()),
        );
        let was_visible = window.is_visible().unwrap_or(false);
        suppress_blur_for_transition(
            &app_move,
            Duration::from_millis(DEFAULT_TRANSITION_SUPPRESS_MS),
        );
        let _ = window.set_size(LogicalSize::new(w as f64, h as f64));

        #[cfg(target_os = "linux")]
        {
            position_window_on_monitor_x11(&window, &app_move, popover_monitor.as_deref(), w, h);
        }
        #[cfg(target_os = "windows")]
        {
            position_window_on_monitor_windows(
                &window,
                popover_monitor.as_deref(),
                w,
                h,
                true,
            );
        }
        #[cfg(target_os = "macos")]
        {
            position_window_on_monitor_macos(
                &window,
                &app_move,
                None,
                popover_monitor.as_deref(),
                None,
                w,
                h,
            );
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
        let _ = popover_monitor;

        let _ = remap_gen;
        if was_visible {
            let _ = window.show();
            let _ = window.set_focus();
        }
    })
    .await;
}

/// Temporarily suppress blur-hide dismissal until `duration` elapses or the window regains focus
/// (e.g. while an external xdg-desktop-portal dialog opens).
pub fn suppress_blur_for(app: &AppHandle, duration: Duration) {
    if let Ok(mut tray_state) = app.state::<AppState>().tray.lock() {
        tray_state
            .blur_guard
            .suppress_until_refocus(duration, Instant::now());
    }
}

/// Temporarily suppress blur-hide dismissal across the entire transition window (even through
/// intermediate focus bounces), e.g. when switching monitors, resizing, or remapping on Wayland.
pub fn suppress_blur_for_transition(app: &AppHandle, duration: Duration) {
    if let Ok(mut tray_state) = app.state::<AppState>().tray.lock() {
        tray_state
            .blur_guard
            .suppress_for_transition(duration, Instant::now());
    }
}

/// Apply `Popover` or `Floating` window chrome and behavior to the main window.
/// When `force_show` is `true`, ensures the window is visible after applying the mode.
pub fn apply_window_mode(app: &AppHandle, mode: WindowMode, force_show: bool) {
    let (popover_monitor, popover_size, ui_zoom, remap_gen) =
        if let Ok(mut tray_state) = app.state::<AppState>().tray.lock() {
            tray_state.window_mode = mode;
            tray_state.blur_guard.suppress_for_transition(
                Duration::from_millis(DEFAULT_TRANSITION_SUPPRESS_MS),
                Instant::now(),
            );
            let generation = tray_state.bump_remap_generation();
            (
                tray_state.popover_monitor.clone(),
                tray_state.popover_size,
                tray_state.ui_zoom,
                generation,
            )
        } else {
            (None, PopoverSize::default(), DEFAULT_UI_ZOOM, 0)
        };

    let Some(window) = app.get_webview_window("main") else {
        return;
    };

    let was_visible = window.is_visible().unwrap_or(false);
    let should_show = was_visible || force_show;

    let (target_w, target_h) = match mode {
        WindowMode::Popover => popover_size.scaled_dimensions(
            ui_zoom,
            preferred_monitor_logical_size(&window, popover_monitor.as_deref()),
        ),
        WindowMode::Floating => clamped_floating_size(
            current_monitor_logical_size(&window, popover_monitor.as_deref()),
            ui_zoom,
        ),
    };

    #[cfg(target_os = "linux")]
    let needs_wayland_remap = is_wayland_session() && was_visible;
    #[cfg(not(target_os = "linux"))]
    let needs_wayland_remap = false;

    if needs_wayland_remap {
        // Hide briefly before remapping so KWin Wayland re-evaluates its Window Rules
        // against the updated title ("VoxLoop" vs "VoxLoop — Floating").
        let _ = window.hide();
    }

    match mode {
        WindowMode::Popover => {
            let _ = window.set_title("VoxLoop");
            let _ = window.set_decorations(false);
            let _ = window.set_resizable(false);
            let _ = window.set_min_size(None::<LogicalSize<f64>>);
            let _ = window.set_max_size(None::<LogicalSize<f64>>);
            let _ = window.set_skip_taskbar(true);
            let _ = window.set_always_on_top(true);
            let _ = window.set_size(LogicalSize::new(target_w as f64, target_h as f64));
            #[cfg(target_os = "linux")]
            if !is_wayland_session() {
                position_window_on_monitor_x11(
                    &window,
                    app,
                    popover_monitor.as_deref(),
                    target_w,
                    target_h,
                );
            }
            #[cfg(target_os = "windows")]
            {
                position_window_on_monitor_windows(
                    &window,
                    popover_monitor.as_deref(),
                    target_w,
                    target_h,
                    true,
                );
            }
            #[cfg(target_os = "macos")]
            {
                position_window_on_monitor_macos(
                    &window,
                    app,
                    None,
                    popover_monitor.as_deref(),
                    None,
                    target_w,
                    target_h,
                );
            }
            #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
            let _ = popover_monitor;
        }
        WindowMode::Floating => {
            let _ = window.set_title("VoxLoop — Floating");
            // Keep frameless chrome; header drag + resize handles let the user move/resize freely.
            let _ = window.set_decorations(false);
            let _ = window.set_resizable(true);
            let _ = window.set_min_size(Some(LogicalSize::new(
                MIN_FLOATING_WIDTH as f64,
                MIN_FLOATING_HEIGHT as f64,
            )));
            let _ = window.set_max_size(None::<LogicalSize<f64>>);
            let _ = window.set_skip_taskbar(false);
            let _ = window.set_always_on_top(false);
            let _ = window.set_size(LogicalSize::new(target_w as f64, target_h as f64));
            #[cfg(target_os = "linux")]
            if !is_wayland_session() {
                position_window_on_monitor_x11(
                    &window,
                    app,
                    popover_monitor.as_deref(),
                    target_w,
                    target_h,
                );
            }
            #[cfg(target_os = "windows")]
            {
                position_window_on_monitor_windows(
                    &window,
                    popover_monitor.as_deref(),
                    target_w,
                    target_h,
                    false,
                );
            }
            #[cfg(target_os = "macos")]
            {
                position_window_on_monitor_macos(
                    &window,
                    app,
                    None,
                    popover_monitor.as_deref(),
                    None,
                    target_w,
                    target_h,
                );
            }
            #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
            let _ = popover_monitor;
        }
    }

    if !should_show {
        return;
    }

    #[cfg(target_os = "linux")]
    if needs_wayland_remap {
        let app_remap = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(WAYLAND_REMAP_DELAY_MS));
            let app_main = app_remap.clone();
            let _ = app_remap.run_on_main_thread(move || {
                let still_current = app_main
                    .state::<AppState>()
                    .tray
                    .lock()
                    .map(|mut tray_state| {
                        if tray_state.remap_generation != remap_gen {
                            return false;
                        }
                        tray_state.blur_guard.suppress_for_transition(
                            Duration::from_millis(DEFAULT_TRANSITION_SUPPRESS_MS),
                            Instant::now(),
                        );
                        true
                    })
                    .unwrap_or(false);
                if !still_current {
                    return;
                }
                if let Some(window) = app_main.get_webview_window("main") {
                    if mode == WindowMode::Floating {
                        let _ = window.set_resizable(true);
                    }
                    let _ = window.set_size(LogicalSize::new(target_w as f64, target_h as f64));
                    let _ = window.unminimize();
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            });
        });
        return;
    }

    let _ = remap_gen;
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
}

fn toggle_window_mode_from_tray(app: &AppHandle) {
    let (next_mode, next_cfg) = {
        let state = app.state::<AppState>();
        match state.tray.lock() {
            Ok(mut guard) => {
                let next = match guard.window_mode {
                    WindowMode::Popover => WindowMode::Floating,
                    WindowMode::Floating => WindowMode::Popover,
                };
                guard.window_mode = next;
                (next, guard.desktop_config())
            }
            Err(_) => (WindowMode::Popover, DesktopConfig::default()),
        }
    };

    crate::persist_desktop_config(app, &next_cfg);
    apply_window_mode(app, next_mode, true);

    if let Err(err) = app.emit(WINDOW_MODE_CHANGED_EVENT, next_mode.as_str()) {
        warn!("Failed to emit {WINDOW_MODE_CHANGED_EVENT}: {err}");
    }
}

/// Build and register the system tray icon (`linux-ksni` on Linux, native tray on Windows/macOS).
pub fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let open_item = MenuItem::with_id(app, MENU_OPEN_ID, "Open VoxLoop", true, None::<&str>)?;
    let toggle_mode_item = MenuItem::with_id(
        app,
        MENU_TOGGLE_MODE_ID,
        "Switch Popover / Floating",
        true,
        None::<&str>,
    )?;
    let quit_item = MenuItem::with_id(app, MENU_QUIT_ID, "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open_item, &toggle_mode_item, &quit_item])?;

    let initial = render_tray_icon(0, false, false, DEFAULT_TRAY_SIZE);
    let icon = Image::new_owned(initial.rgba, initial.width, initial.height);

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .tooltip("VoxLoop")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            MENU_OPEN_ID => show_window(app),
            MENU_TOGGLE_MODE_ID => toggle_window_mode_from_tray(app),
            MENU_QUIT_ID => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            #[cfg(target_os = "windows")]
            {
                tauri_plugin_positioner::on_tray_event(tray.app_handle(), &event);
            }

            if let TrayIconEvent::Click {
                position,
                rect,
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let click = extract_tray_click(position, rect);
                toggle_window_from_tray(tray.app_handle(), Some(click));
            }
        })
        .build(app)?;

    Ok(())
}

/// Re-render and push the dynamic RGBA tray icon + tooltip reflecting unread count and PTT state.
pub fn refresh_tray_icon(app: &AppHandle) {
    let (unread_count, recording, dnd) = {
        let state = app.state::<AppState>();
        match state.tray.lock() {
            Ok(guard) => (guard.unread_count, guard.recording, guard.dnd),
            Err(_) => return,
        }
    };

    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };

    let rendered = render_tray_icon(unread_count, recording, dnd, DEFAULT_TRAY_SIZE);
    let image = Image::new_owned(rendered.rgba, rendered.width, rendered.height);
    if let Err(err) = tray.set_icon(Some(image)) {
        warn!("Failed to update tray icon: {err}");
    }

    let tooltip = if recording {
        "VoxLoop — Recording...".to_string()
    } else if dnd && unread_count == 0 {
        "VoxLoop — Do Not Disturb".to_string()
    } else if dnd && unread_count == 1 {
        "VoxLoop — DND · 1 waiting".to_string()
    } else if dnd {
        format!("VoxLoop — DND · {unread_count} waiting")
    } else if unread_count == 0 {
        "VoxLoop".to_string()
    } else if unread_count == 1 {
        "VoxLoop — 1 waiting".to_string()
    } else {
        format!("VoxLoop — {unread_count} waiting")
    };
    let _ = tray.set_tooltip(Some(tooltip));
}

/// Show and focus the main window, anchoring to the preferred monitor or system tray in Popover mode.
pub fn show_window(app: &AppHandle) {
    show_window_for_click(app, None);
}

/// Show and focus the main window, preferring the clicked monitor when triggered from a tray click.
pub fn show_window_for_click(app: &AppHandle, click: Option<TrayClickContext>) {
    hide_recording_overlay(app);
    let clicked_monitor = click.as_ref().and_then(|c| resolve_clicked_monitor(app, c));

    let (window_mode, popover_monitor, popover_size, ui_zoom, remap_gen) =
        if let Ok(mut tray_state) = app.state::<AppState>().tray.lock() {
            tray_state.blur_guard.clear();
            let generation = tray_state.bump_remap_generation();
            if let Some(ref mon) = clicked_monitor {
                tray_state.last_tray_monitor = Some(mon.name.clone());
            }
            (
                tray_state.window_mode,
                tray_state.popover_monitor.clone(),
                tray_state.popover_size,
                tray_state.ui_zoom,
                generation,
            )
        } else {
            (
                WindowMode::Popover,
                None,
                PopoverSize::default(),
                DEFAULT_UI_ZOOM,
                0,
            )
        };

    let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        return;
    };

    let target_monitor_name = clicked_monitor
        .as_ref()
        .map(|m| m.name.as_str())
        .or(popover_monitor.as_deref());

    #[cfg(target_os = "linux")]
    if window_mode == WindowMode::Popover {
        let (w, h) = popover_size.scaled_dimensions(
            ui_zoom,
            preferred_monitor_logical_size(&window, target_monitor_name),
        );
        if is_wayland_session() {
            let needs_kwin_sync = app
                .state::<AppState>()
                .tray
                .lock()
                .ok()
                .map(|tray_state| match target_monitor_name {
                    Some(target) => tray_state.last_kwin_popover_monitor.as_deref() != Some(target),
                    None => false,
                })
                .unwrap_or(false);

            if needs_kwin_sync {
                if let Some(target_owned) = target_monitor_name.map(ToString::to_string) {
                    suppress_blur_for_transition(
                        app,
                        Duration::from_millis(DEFAULT_TRANSITION_SUPPRESS_MS),
                    );
                    let app_bg = app.clone();
                    std::thread::spawn(move || {
                        if let Err(err) = sync_kde_kwin_popover_rule(
                            &app_bg,
                            Some(target_owned.as_str()),
                            popover_size,
                            ui_zoom,
                        ) {
                            warn!("Failed to sync KWin popover rule for clicked monitor: {err}");
                        }
                        std::thread::sleep(Duration::from_millis(WAYLAND_REMAP_DELAY_MS));
                        let app_main = app_bg.clone();
                        let _ = app_bg.run_on_main_thread(move || {
                            let still_current = app_main
                                .state::<AppState>()
                                .tray
                                .lock()
                                .map(|mut tray_state| {
                                    if tray_state.remap_generation != remap_gen {
                                        return false;
                                    }
                                    tray_state.blur_guard.suppress_for_transition(
                                        Duration::from_millis(DEFAULT_TRANSITION_SUPPRESS_MS),
                                        Instant::now(),
                                    );
                                    true
                                })
                                .unwrap_or(false);
                            if !still_current {
                                return;
                            }
                            if let Some(win) = app_main.get_webview_window(MAIN_WINDOW_LABEL) {
                                let _ = win.set_size(LogicalSize::new(w as f64, h as f64));
                                let _ = win.unminimize();
                                let _ = win.show();
                                let _ = win.set_focus();
                            }
                        });
                    });
                    return;
                }
            }
        } else {
            let _ = window.set_size(LogicalSize::new(w as f64, h as f64));
            position_window_on_monitor_x11(&window, app, target_monitor_name, w, h);
        }
    }

    #[cfg(target_os = "windows")]
    if window_mode == WindowMode::Popover {
        let (w, h) = popover_size.scaled_dimensions(
            ui_zoom,
            preferred_monitor_logical_size(&window, target_monitor_name),
        );
        let _ = window.set_size(LogicalSize::new(w as f64, h as f64));
        position_window_on_monitor_windows(
            &window,
            target_monitor_name,
            w,
            h,
            target_monitor_name.is_none(),
        );
    }

    #[cfg(target_os = "macos")]
    if window_mode == WindowMode::Popover {
        let (w, h) = popover_size.scaled_dimensions(
            ui_zoom,
            preferred_monitor_logical_size(&window, target_monitor_name),
        );
        let _ = window.set_size(LogicalSize::new(w as f64, h as f64));
        position_window_on_monitor_macos(
            &window,
            app,
            clicked_monitor.as_ref(),
            popover_monitor.as_deref(),
            click.as_ref(),
            w,
            h,
        );
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    let _ = (window_mode, popover_monitor, popover_size, ui_zoom, target_monitor_name);

    let _ = remap_gen;
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
}

/// Wrap `"recording-hud"`'s `WebKitWebView` inside a `PolicyType::External` `GtkScrolledWindow`
/// (`propagate_natural_width/height = false`, `ShadowType::None`) so GTK3 never inherits either
/// GTK's `200×200` empty-child fallback OR `WebKitWebView`'s sticky high-water-mark natural size
/// when shrinking from Compact (`372×154`) back down to Tiny Pill (`244×44`).
#[cfg(target_os = "linux")]
fn ensure_hud_scrolled_wrapper(hud: &tauri::WebviewWindow) {
    use gtk::prelude::{BoxExt, Cast, ContainerExt, ObjectExt, ScrolledWindowExt, WidgetExt};

    let _ = hud.with_webview(|webview| {
        let wv = webview.inner();
        let Some(parent) = wv.parent() else {
            return;
        };
        if parent.is::<gtk::ScrolledWindow>() {
            return;
        }
        let Ok(vbox) = parent.downcast::<gtk::Box>() else {
            return;
        };
        let sw = gtk::ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
        sw.set_policy(gtk::PolicyType::External, gtk::PolicyType::External);
        sw.set_shadow_type(gtk::ShadowType::None);
        sw.set_propagate_natural_width(false);
        sw.set_propagate_natural_height(false);
        vbox.remove(&wv);
        sw.add(&wv);
        vbox.pack_start(&sw, true, true, 0);
        sw.show();
        wv.show();
    });
}

/// Apply exact logical dimensions to the secondary `"recording-hud"` window.
///
/// On Linux GTK3, a `GtkWindow` defaults its natural size to `200×200` whenever its child
/// `WebKitWebView` reports `(0, 0)` preferred size, and once `WebKitWebView` has been laid out at a
/// larger size (e.g. Compact `372×154`), its `get_preferred_width/height` natural size stays stuck
/// at that high-water mark. Wrapping `WebKitWebView` in a non-propagating `GtkScrolledWindow` and
/// applying explicit `(w, h)` size requests on the wrapper, webview, and window enforces the exact
/// size in both directions (`244×44` ↔ `372×154`) while keeping `resizable: false`.
pub(crate) fn apply_hud_window_size(hud: &tauri::WebviewWindow, w: u32, h: u32) {
    #[cfg(target_os = "linux")]
    {
        use gtk::prelude::{GtkWindowExt, ObjectExt, WidgetExt};

        ensure_hud_scrolled_wrapper(hud);
        let wi = w as i32;
        let hi = h as i32;
        let _ = hud.with_webview(move |webview| {
            let wv = webview.inner();
            wv.set_size_request(wi, hi);
            if let Some(parent) = wv.parent() {
                if parent.is::<gtk::ScrolledWindow>() {
                    parent.set_size_request(wi, hi);
                }
            }
        });
        if let Ok(gtk_win) = hud.gtk_window() {
            gtk_win.set_size_request(wi, hi);
            let was_resizable = gtk_win.is_resizable();
            if !was_resizable {
                gtk_win.set_resizable(true);
            }
            gtk_win.set_default_size(wi, hi);
            gtk_win.resize(wi, hi);
            if !was_resizable {
                gtk_win.set_resizable(false);
            }
        }
    }

    let _ = hud.set_size(LogicalSize::new(w as f64, h as f64));
}

/// Initialize the hidden `"recording-hud"` window's title and exact GTK size request at startup
/// so its first map never hits GTK3's `200×200` empty-child fallback.
pub fn init_recording_hud_window(app: &AppHandle, initial_mode: RecordingIndicatorMode) {
    let Some(hud) = app.get_webview_window(RECORDING_HUD_WINDOW_LABEL) else {
        return;
    };
    let effective = match initial_mode {
        RecordingIndicatorMode::Compact => RecordingIndicatorMode::Compact,
        RecordingIndicatorMode::Pill | RecordingIndicatorMode::Full => RecordingIndicatorMode::Pill,
    };
    let (w, h) = effective.overlay_dimensions().unwrap_or((244, 44));
    let _ = hud.set_title(recording_hud_title(effective));
    #[cfg(target_os = "linux")]
    {
        use gtk::prelude::GtkWindowExt;
        if let Ok(gtk_win) = hud.gtk_window() {
            gtk_win.set_accept_focus(false);
            gtk_win.set_focus_on_map(false);
        }
    }
    apply_hud_window_size(&hud, w, h);
}

/// Initialize the hidden `"screenshot-notice"` overlay window as non-focusable
/// and sized to `SCREENSHOT_NOTICE_WIDTH×SCREENSHOT_NOTICE_HEIGHT` (`392×124`) so its first map
/// never hits GTK3's `200×200` empty-child fallback.
pub fn init_screenshot_notice_window(app: &AppHandle) {
    let Some(win) = app.get_webview_window(SCREENSHOT_NOTICE_WINDOW_LABEL) else {
        return;
    };
    let _ = win.set_title(SCREENSHOT_NOTICE_WINDOW_TITLE);
    #[cfg(target_os = "linux")]
    {
        use gtk::prelude::GtkWindowExt;
        if let Ok(gtk_win) = win.gtk_window() {
            gtk_win.set_accept_focus(false);
            gtk_win.set_focus_on_map(false);
        }
    }
    // On Linux GTK3/Wayland, tao's CursorIgnoreEvents(true) calls
    // `window.window().unwrap().input_shape_combine_region(1x1)`, which panics on unrealized
    // windows and can interfere with Wayland surface mapping. Linux relies on GTK
    // `accept_focus=false` + KWin `acceptfocus=false`/`fsplevel=4` instead.
    #[cfg(not(target_os = "linux"))]
    {
        let _ = win.set_ignore_cursor_events(true);
    }
    apply_hud_window_size(&win, SCREENSHOT_NOTICE_WIDTH, SCREENSHOT_NOTICE_HEIGHT);
}

/// Show and position the secondary `"recording-hud"` overlay window for `Compact` (`372×154`)
/// or `Pill` (`244×44`) mode at the same bottom-right anchor as the tray popover without opening `"main"`.
pub fn show_recording_overlay(app: &AppHandle, mode: RecordingIndicatorMode) {
    let Some((w, h)) = mode.overlay_dimensions() else {
        return;
    };

    // Never pop the overlay on top of an already-visible main window.
    if app
        .get_webview_window(MAIN_WINDOW_LABEL)
        .is_some_and(|w| w.is_visible().unwrap_or(false))
    {
        return;
    }

    let Some(hud) = app.get_webview_window(RECORDING_HUD_WINDOW_LABEL) else {
        return;
    };

    let currently_visible = hud.is_visible().unwrap_or(false);
    #[cfg(target_os = "linux")]
    let (preferred_monitor, already_active, kwin_already_synced, show_gen) = {
        let state = app.state::<AppState>();
        match state.tray.lock() {
            Ok(mut tray_state) => {
                let pref = tray_state
                    .popover_monitor
                    .clone()
                    .or_else(|| tray_state.last_tray_monitor.clone());
                let key = (pref.clone(), mode);
                let in_flight = tray_state.hud_sync_in_flight.as_ref() == Some(&key);
                let active =
                    (tray_state.hud_active_mode == Some(mode) && currently_visible) || in_flight;
                let synced = tray_state.last_kwin_hud_monitor.is_some()
                    && tray_state.last_kwin_hud_pref.as_ref() == Some(&pref);
                let generation = if active {
                    tray_state.hud_show_generation
                } else {
                    tray_state.bump_hud_show_generation()
                };
                if !active && is_wayland_session() && (!synced || currently_visible) {
                    tray_state.hud_active_mode = Some(mode);
                    tray_state.hud_sync_in_flight = Some(key);
                }
                (pref, active, synced, generation)
            }
            Err(_) => (None, false, false, 0),
        }
    };
    #[cfg(not(target_os = "linux"))]
    let (preferred_monitor, already_active) = {
        let state = app.state::<AppState>();
        match state.tray.lock() {
            Ok(tray_state) => (
                tray_state
                    .popover_monitor
                    .clone()
                    .or_else(|| tray_state.last_tray_monitor.clone()),
                tray_state.hud_active_mode == Some(mode) && currently_visible,
            ),
            Err(_) => (None, false),
        }
    };

    if already_active {
        return;
    }

    #[cfg(target_os = "linux")]
    if is_wayland_session() && (!kwin_already_synced || currently_visible) {
        if currently_visible {
            let _ = hud.hide();
        }
        let app_bg = app.clone();
        let pref_bg = preferred_monitor.clone();
        std::thread::spawn(move || {
            let reconfigured = if !kwin_already_synced {
                match sync_kde_kwin_hud_rules(&app_bg, pref_bg.as_deref()) {
                    Ok(changed) => changed,
                    Err(err) => {
                        warn!("Failed to sync KWin recording HUD rules: {err}");
                        false
                    }
                }
            } else {
                false
            };
            if reconfigured {
                std::thread::sleep(Duration::from_millis(140));
            } else if currently_visible {
                std::thread::sleep(Duration::from_millis(WAYLAND_REMAP_DELAY_MS));
            }
            let app_main = app_bg.clone();
            let _ = app_bg.run_on_main_thread(move || {
                let still_current = app_main
                    .state::<AppState>()
                    .tray
                    .lock()
                    .map(|mut tray_state| {
                        if tray_state.hud_show_generation != show_gen {
                            return false;
                        }
                        tray_state.hud_sync_in_flight = None;
                        tray_state.hud_active_mode == Some(mode)
                    })
                    .unwrap_or(false);
                if !still_current {
                    return;
                }
                if app_main
                    .get_webview_window(MAIN_WINDOW_LABEL)
                    .is_some_and(|w| w.is_visible().unwrap_or(false))
                {
                    return;
                }
                if let Some(hud_win) = app_main.get_webview_window(RECORDING_HUD_WINDOW_LABEL) {
                    let _ = hud_win.set_title(recording_hud_title(mode));
                    apply_hud_window_size(&hud_win, w, h);
                    let _ = hud_win.show();
                }
            });
        });
        return;
    }

    let _ = hud.set_title(recording_hud_title(mode));
    apply_hud_window_size(&hud, w, h);

    #[cfg(target_os = "linux")]
    if !is_wayland_session() {
        position_window_on_monitor_x11(&hud, app, preferred_monitor.as_deref(), w, h);
    }

    #[cfg(target_os = "windows")]
    {
        position_hud_window_windows(&hud, preferred_monitor.as_deref(), w, h);
    }

    #[cfg(target_os = "macos")]
    {
        position_hud_window_macos(&hud, app, preferred_monitor.as_deref(), w, h);
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    let _ = preferred_monitor;

    if let Ok(mut tray_state) = app.state::<AppState>().tray.lock() {
        tray_state.hud_active_mode = Some(mode);
    }

    let _ = hud.show();
}

/// Hide the secondary `"recording-hud"` overlay window cleanly.
pub fn hide_recording_overlay(app: &AppHandle) {
    if let Ok(mut tray_state) = app.state::<AppState>().tray.lock() {
        tray_state.bump_hud_show_generation();
        tray_state.hud_active_mode = None;
        #[cfg(target_os = "linux")]
        {
            tray_state.hud_sync_in_flight = None;
        }
    }
    if let Some(hud) = app.get_webview_window(RECORDING_HUD_WINDOW_LABEL) {
        let _ = hud.hide();
    }
}

/// Record that `"recording-hud"` was hidden (e.g. via `CloseRequested`).
pub fn on_recording_hud_hidden(app: &AppHandle) {
    if let Ok(mut tray_state) = app.state::<AppState>().tray.lock() {
        tray_state.bump_hud_show_generation();
        tray_state.hud_active_mode = None;
        #[cfg(target_os = "linux")]
        {
            tray_state.hud_sync_in_flight = None;
        }
    }
}

/// Hide `"recording-hud"` and open/focus `"main"`.
pub fn expand_recording_overlay_to_main(app: &AppHandle) {
    hide_recording_overlay(app);
    show_window(app);
}

/// Synchronize `"recording-hud"` visibility, tray recording state, and geometry from a `sync_recording_hud_state` payload.
pub fn handle_hud_state_sync(app: &AppHandle, payload: &serde_json::Value) {
    let phase = payload
        .get("phase")
        .and_then(|v| v.as_str())
        .unwrap_or("idle");

    let is_recording = phase == "recording";
    let recording_changed = app
        .state::<AppState>()
        .tray
        .lock()
        .map(|mut t| {
            let prev = t.recording;
            t.recording = is_recording;
            prev != is_recording
        })
        .unwrap_or(false);

    if recording_changed {
        let app_tray = app.clone();
        let _ = app.run_on_main_thread(move || {
            refresh_tray_icon(&app_tray);
        });
    }

    if phase == "idle" {
        let app_main = app.clone();
        let _ = app.run_on_main_thread(move || {
            hide_recording_overlay(&app_main);
        });
        return;
    }

    let mode = if phase == "speaking" {
        RecordingIndicatorMode::Compact
    } else {
        let requested_mode = payload
            .get("mode")
            .and_then(|v| v.as_str())
            .and_then(|s| RecordingIndicatorMode::from_str(s).ok());

        requested_mode.unwrap_or_else(|| {
            app.state::<AppState>()
                .tray
                .lock()
                .map(|t| t.recording_indicator)
                .unwrap_or(RecordingIndicatorMode::Full)
        })
    };

    let app_main = app.clone();
    let _ = app.run_on_main_thread(move || match mode {
        RecordingIndicatorMode::Full => hide_recording_overlay(&app_main),
        RecordingIndicatorMode::Compact | RecordingIndicatorMode::Pill => {
            show_recording_overlay(&app_main, mode);
        }
    });
}

/// Ensure the configured Push-to-Talk UI is visible when PTT starts:
/// - If `"main"` is already visible, keep recording inside `"main"`.
/// - If `"main"` is hidden:
///   - `Full` -> show `"main"` window.
///   - `Compact` / `Pill` -> keep `"main"` hidden and show `"recording-hud"`.
pub fn ensure_window_visible_for_ptt(app: &AppHandle) {
    let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        return;
    };
    if window.is_visible().unwrap_or(false) {
        return;
    }

    let mode = app
        .state::<AppState>()
        .tray
        .lock()
        .map(|t| t.recording_indicator)
        .unwrap_or(RecordingIndicatorMode::Full);

    match mode {
        RecordingIndicatorMode::Full => show_window(app),
        RecordingIndicatorMode::Compact | RecordingIndicatorMode::Pill => {
            show_recording_overlay(app, mode);
        }
    }
}

/// Hide the main popover window cleanly to the system tray.
pub fn hide_window(app: &AppHandle) {
    if let Ok(mut tray_state) = app.state::<AppState>().tray.lock() {
        tray_state.bump_remap_generation();
    }
    if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        let _ = window.hide();
    }
}

/// Toggle popover visibility from a tray left-click using the 150 ms blur-hide guard.
pub fn toggle_window_from_tray(app: &AppHandle, click: Option<TrayClickContext>) {
    let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        return;
    };
    let currently_visible = window.is_visible().unwrap_or(false);

    let action = {
        let state = app.state::<AppState>();
        match state.tray.lock() {
            Ok(mut guard) => guard
                .blur_guard
                .decide_tray_toggle(currently_visible, Instant::now()),
            Err(_) => return,
        }
    };

    match action {
        ToggleAction::Hide => hide_window(app),
        ToggleAction::Show => show_window_for_click(app, click),
        ToggleAction::IgnoreRecentBlur => {}
    }
}

/// Toggle popover visibility from `--toggle` CLI activation (bypasses blur guard).
pub fn toggle_window_cli(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    if window.is_visible().unwrap_or(false) {
        hide_window(app);
    } else {
        show_window(app);
    }
}

/// Handle `WindowEvent::Focused` changes for click-outside dismiss with blur-hide guard.
pub fn handle_window_focus_changed(app: &AppHandle, focused: bool) {
    if focused {
        if let Ok(mut tray_state) = app.state::<AppState>().tray.lock() {
            tray_state.blur_guard.on_focus_gained(Instant::now());
        }
        return;
    }

    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let currently_visible = window.is_visible().unwrap_or(false);

    let should_hide = {
        let state = app.state::<AppState>();
        let now = Instant::now();
        match state.tray.lock() {
            Ok(mut tray_state) => {
                // Never auto-hide floating windows or while Push-to-Talk is actively transmitting.
                if tray_state.window_mode == WindowMode::Floating || tray_state.recording {
                    false
                } else {
                    tray_state.blur_guard.on_focus_lost(currently_visible, now)
                }
            }
            Err(_) => false,
        }
    };

    if should_hide {
        let _ = window.hide();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_kscreen_doctor_output_with_ansi_and_scaling() {
        let sample = "\
\x1b[01;32mOutput:\x1b[0;0m 1 DP-1\r
\tenabled\r
\tconnected\r
\tpriority 2\r
\tGeometry: 0,0 3840x2160\r
\tScale: 1.5\r
\x1b[01;32mOutput:\x1b[0;0m 2 DP-2\r
\tenabled\r
\tconnected\r
\tpriority 1\r
\tGeometry: 2560,0 2560x1440\r
\tScale: 1\r
Output: 3 HDMI-A-1\r
\tdisabled\r
\tdisconnected\r
\tpriority 0\r
\tGeometry: 0,0 0x0\r
\tScale: 1\r
";
        let monitors = parse_kscreen_doctor_output(sample);
        assert_eq!(monitors.len(), 2);
        assert_eq!(monitors[0].name, "DP-1");
        assert_eq!(monitors[0].x, 0);
        assert_eq!(monitors[0].y, 0);
        assert_eq!(monitors[0].width, 2560);
        assert_eq!(monitors[0].height, 1440);
        assert!((monitors[0].scale - 1.5).abs() < 1e-6);
        assert!(!monitors[0].is_primary);

        assert_eq!(monitors[1].name, "DP-2");
        assert_eq!(monitors[1].x, 2560);
        assert_eq!(monitors[1].y, 0);
        assert_eq!(monitors[1].width, 2560);
        assert_eq!(monitors[1].height, 1440);
        assert!(monitors[1].is_primary);

        // Preferred exact / case-insensitive match
        assert_eq!(
            compute_popover_position(&monitors, Some("dp-1"), PopoverSize::Small),
            Some((2560 - 378 - 16, 1440 - 560 - 64, "DP-1".to_string()))
        );
        // Primary fallback when preferred is None or missing
        assert_eq!(
            compute_popover_position(&monitors, None, PopoverSize::Medium),
            Some((2560 + 2560 - 430 - 16, 1440 - 660 - 64, "DP-2".to_string()))
        );
        assert_eq!(
            compute_popover_position(&monitors, Some("HDMI-A-9"), PopoverSize::Large),
            Some((2560 + 2560 - 500 - 16, 1440 - 760 - 64, "DP-2".to_string()))
        );
    }
}
