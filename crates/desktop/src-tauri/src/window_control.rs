//! Remote desktop window control executor for VoxLoop Desktop.
//!
//! Primary Linux backend uses KDE Plasma 6 KWin scripting over D-Bus (`org.kde.KWin /Scripting`)
//! via `zbus` with a pure in-memory `callDBus` callback (zero temp output files, works on both
//! Wayland and X11). Falls back to X11 `wmctrl`/`xdotool` when KWin D-Bus is unavailable on X11.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter, LogicalPosition, Manager};
#[cfg(target_os = "linux")]
use voxloop_desktop_core::WindowAction;
use voxloop_desktop_core::{
    DesktopMonitorInfo, SCREENSHOT_NOTICE_EVENT, ScreenshotNoticeAnchor, ScreenshotNoticePayload,
    WindowActionEvent, WindowActionResult, compute_screenshot_notice_rect,
};

static SCREENSHOT_NOTICE_GEN: AtomicU64 = AtomicU64::new(0);

const SCREENSHOT_NOTICE_HOLD_MS: u64 = 2600;
const SCREENSHOT_NOTICE_REEMIT_DELAY_MS: u64 = 120;
const SCREENSHOT_NOTICE_FADE_MS: u64 = 280;
#[cfg(target_os = "linux")]
const KWIN_POSITION_MAX_ATTEMPTS: usize = 15;
#[cfg(target_os = "linux")]
const KWIN_POSITION_RETRY_MS: u64 = 25;

fn store_screenshot_notice_state(app: &AppHandle, payload: &ScreenshotNoticePayload) {
    if let Ok(mut guard) = app.state::<crate::AppState>().screenshot_notice.lock() {
        *guard = Some(payload.clone());
    }
}

fn next_screenshot_notice_generation() -> u64 {
    SCREENSHOT_NOTICE_GEN.fetch_add(1, Ordering::SeqCst) + 1
}

fn valid_rect(rect: Option<(i32, i32, u32, u32)>) -> Option<(i32, i32, u32, u32)> {
    rect.filter(|&(_, _, w, h)| w > 0 && h > 0)
}

fn active_monitor_rect(monitors: &[DesktopMonitorInfo]) -> Option<(i32, i32, u32, u32)> {
    monitors
        .iter()
        .find(|m| m.active && m.width > 0 && m.height > 0)
        .or_else(|| monitors.iter().find(|m| m.width > 0 && m.height > 0))
        .map(|m| (m.x, m.y, m.width, m.height))
}

fn containing_monitor_rect(
    monitors: &[DesktopMonitorInfo],
    rect: (i32, i32, u32, u32),
) -> Option<(i32, i32, u32, u32)> {
    let (rx, ry, rw, rh) = rect;
    let cx = i64::from(rx) + i64::from(rw) / 2;
    let cy = i64::from(ry) + i64::from(rh) / 2;

    if let Some(m) = monitors.iter().find(|m| {
        m.width > 0
            && m.height > 0
            && cx >= i64::from(m.x)
            && cx < i64::from(m.x) + i64::from(m.width)
            && cy >= i64::from(m.y)
            && cy < i64::from(m.y) + i64::from(m.height)
    }) {
        return Some((m.x, m.y, m.width, m.height));
    }

    let r_x1 = i64::from(rx);
    let r_y1 = i64::from(ry);
    let r_x2 = r_x1 + i64::from(rw);
    let r_y2 = r_y1 + i64::from(rh);

    monitors
        .iter()
        .filter(|m| m.width > 0 && m.height > 0)
        .filter_map(|m| {
            let m_x1 = i64::from(m.x);
            let m_y1 = i64::from(m.y);
            let m_x2 = m_x1 + i64::from(m.width);
            let m_y2 = m_y1 + i64::from(m.height);
            let ox = (r_x2.min(m_x2) - r_x1.max(m_x1)).max(0);
            let oy = (r_y2.min(m_y2) - r_y1.max(m_y1)).max(0);
            let area = ox.saturating_mul(oy);
            (area > 0).then_some((area, (m.x, m.y, m.width, m.height)))
        })
        .max_by_key(|&(area, _)| area)
        .map(|(_, r)| r)
        .or_else(|| active_monitor_rect(monitors))
}

async fn resolve_notice_monitors(app: &AppHandle) -> Vec<DesktopMonitorInfo> {
    #[cfg(target_os = "linux")]
    {
        if let Ok(mons) = linux::list_monitors().await
            && !mons.is_empty()
        {
            return mons;
        }
    }
    crate::tray::enumerate_monitors(app)
        .into_iter()
        .filter(|m| m.width > 0 && m.height > 0)
        .map(|m| DesktopMonitorInfo {
            name: m.name,
            model: String::new(),
            x: m.x,
            y: m.y,
            width: m.width as u32,
            height: m.height as u32,
            scale: m.scale,
            portrait: m.height > m.width,
            active: m.is_primary,
        })
        .collect()
}

async fn run_screenshot_notice(
    app: AppHandle,
    generation: u64,
    target_rect: Option<(i32, i32, u32, u32)>,
    bounds_rect: Option<(i32, i32, u32, u32)>,
    anchor: ScreenshotNoticeAnchor,
    target_label: String,
    by_label: Option<String>,
    detail: Option<String>,
) {
    if SCREENSHOT_NOTICE_GEN.load(Ordering::SeqCst) != generation {
        return;
    }

    let valid_target = valid_rect(target_rect);
    let valid_bounds = valid_rect(bounds_rect);

    let (target_box, resolved_bounds, effective_anchor) = match (valid_target, valid_bounds) {
        (Some(tr), Some(br)) => (tr, Some(br), anchor),
        (Some(tr), None) => {
            let monitors = resolve_notice_monitors(&app).await;
            let bounds = containing_monitor_rect(&monitors, tr);
            (tr, bounds, anchor)
        }
        (None, Some(br)) => (br, Some(br), ScreenshotNoticeAnchor::ScreenCenter),
        (None, None) => {
            let monitors = resolve_notice_monitors(&app).await;
            let Some(mon_rect) = active_monitor_rect(&monitors) else {
                return;
            };
            (mon_rect, Some(mon_rect), ScreenshotNoticeAnchor::ScreenCenter)
        }
    };

    if SCREENSHOT_NOTICE_GEN.load(Ordering::SeqCst) != generation {
        return;
    }

    let (x, y) = compute_screenshot_notice_rect(
        target_box,
        resolved_bounds,
        crate::tray::SCREENSHOT_NOTICE_WIDTH,
        crate::tray::SCREENSHOT_NOTICE_HEIGHT,
        effective_anchor,
    );

    if app
        .get_webview_window(crate::tray::SCREENSHOT_NOTICE_WINDOW_LABEL)
        .is_none()
    {
        return;
    }

    let hidden_payload = ScreenshotNoticePayload {
        visible: false,
        target: target_label.clone(),
        by: by_label.clone(),
        detail: detail.clone(),
        generation,
    };
    store_screenshot_notice_state(&app, &hidden_payload);
    let _ = app.emit_to(
        crate::tray::SCREENSHOT_NOTICE_WINDOW_LABEL,
        SCREENSHOT_NOTICE_EVENT,
        &hidden_payload,
    );

    #[cfg(target_os = "linux")]
    let is_wayland = crate::tray::is_wayland_session();
    #[cfg(not(target_os = "linux"))]
    let is_wayland = false;

    let mut positioned_ok = !is_wayland;
    let mut position_detail: Option<String> = None;
    let mut position_error: Option<String> = None;

    if is_wayland {
        let app_show = app.clone();
        let shown = crate::tray::run_on_main_thread_async(&app, move || {
            let Some(win) =
                app_show.get_webview_window(crate::tray::SCREENSHOT_NOTICE_WINDOW_LABEL)
            else {
                return false;
            };
            crate::tray::apply_hud_window_size(
                &win,
                crate::tray::SCREENSHOT_NOTICE_WIDTH,
                crate::tray::SCREENSHOT_NOTICE_HEIGHT,
            );
            let _ = win.show();
            true
        })
        .await
        .unwrap_or(false);
        if !shown {
            return;
        }

        #[cfg(target_os = "linux")]
        {
            for attempt in 0..KWIN_POSITION_MAX_ATTEMPTS {
                if SCREENSHOT_NOTICE_GEN.load(Ordering::SeqCst) != generation {
                    return;
                }
                match linux::position_window_by_title(
                    crate::tray::SCREENSHOT_NOTICE_WINDOW_TITLE,
                    x,
                    y,
                    crate::tray::SCREENSHOT_NOTICE_WIDTH,
                    crate::tray::SCREENSHOT_NOTICE_HEIGHT,
                )
                .await
                {
                    Ok((true, msg)) => {
                        positioned_ok = true;
                        position_detail = Some(msg);
                        break;
                    }
                    Ok((false, msg)) => {
                        position_detail = Some(msg);
                        if attempt + 1 < KWIN_POSITION_MAX_ATTEMPTS {
                            tokio::time::sleep(Duration::from_millis(KWIN_POSITION_RETRY_MS)).await;
                        }
                    }
                    Err(err) => {
                        position_error = Some(err);
                        break;
                    }
                }
            }
        }
    } else {
        let app_show = app.clone();
        let shown = crate::tray::run_on_main_thread_async(&app, move || {
            let Some(win) =
                app_show.get_webview_window(crate::tray::SCREENSHOT_NOTICE_WINDOW_LABEL)
            else {
                return false;
            };
            crate::tray::apply_hud_window_size(
                &win,
                crate::tray::SCREENSHOT_NOTICE_WIDTH,
                crate::tray::SCREENSHOT_NOTICE_HEIGHT,
            );
            #[cfg(not(target_os = "linux"))]
            {
                let _ = win.set_ignore_cursor_events(true);
            }
            let _ = win.set_position(LogicalPosition::new(x as f64, y as f64));
            let _ = win.show();
            true
        })
        .await
        .unwrap_or(false);
        if !shown {
            return;
        }
    }

    if SCREENSHOT_NOTICE_GEN.load(Ordering::SeqCst) != generation {
        return;
    }

    tracing::info!(
        target = %target_label,
        by = ?by_label,
        detail = ?detail,
        anchor = ?effective_anchor,
        x,
        y,
        width = crate::tray::SCREENSHOT_NOTICE_WIDTH,
        height = crate::tray::SCREENSHOT_NOTICE_HEIGHT,
        is_wayland,
        positioned_ok,
        position_detail = ?position_detail,
        position_error = ?position_error,
        "Showing screenshot notice"
    );

    let visible_payload = ScreenshotNoticePayload {
        visible: true,
        target: target_label.clone(),
        by: by_label.clone(),
        detail: detail.clone(),
        generation,
    };
    store_screenshot_notice_state(&app, &visible_payload);
    let _ = app.emit_to(
        crate::tray::SCREENSHOT_NOTICE_WINDOW_LABEL,
        SCREENSHOT_NOTICE_EVENT,
        &visible_payload,
    );

    tokio::time::sleep(Duration::from_millis(SCREENSHOT_NOTICE_REEMIT_DELAY_MS)).await;
    if SCREENSHOT_NOTICE_GEN.load(Ordering::SeqCst) != generation {
        return;
    }
    let _ = app.emit_to(
        crate::tray::SCREENSHOT_NOTICE_WINDOW_LABEL,
        SCREENSHOT_NOTICE_EVENT,
        &visible_payload,
    );

    tokio::time::sleep(Duration::from_millis(
        SCREENSHOT_NOTICE_HOLD_MS.saturating_sub(SCREENSHOT_NOTICE_REEMIT_DELAY_MS),
    ))
    .await;
    if SCREENSHOT_NOTICE_GEN.load(Ordering::SeqCst) != generation {
        return;
    }

    let fade_payload = ScreenshotNoticePayload {
        visible: false,
        target: target_label,
        by: by_label,
        detail,
        generation,
    };
    store_screenshot_notice_state(&app, &fade_payload);
    let _ = app.emit_to(
        crate::tray::SCREENSHOT_NOTICE_WINDOW_LABEL,
        SCREENSHOT_NOTICE_EVENT,
        &fade_payload,
    );

    tokio::time::sleep(Duration::from_millis(SCREENSHOT_NOTICE_FADE_MS)).await;
    if SCREENSHOT_NOTICE_GEN.load(Ordering::SeqCst) != generation {
        return;
    }

    let app_hide = app.clone();
    let _ = crate::tray::run_on_main_thread_async(&app, move || {
        if let Some(win) = app_hide.get_webview_window(crate::tray::SCREENSHOT_NOTICE_WINDOW_LABEL)
        {
            let _ = win.hide();
        }
    })
    .await;
}

/// Show a brief, non-focus-stealing, click-through screenshot notice overlay positioned at
/// `target_rect` using `anchor` (or falling back to centered on `bounds_rect` / active monitor)
/// in a detached async task.
pub fn show_screenshot_notice(
    app: AppHandle,
    target_rect: Option<(i32, i32, u32, u32)>,
    bounds_rect: Option<(i32, i32, u32, u32)>,
    anchor: ScreenshotNoticeAnchor,
    target_label: String,
    by_label: Option<String>,
    detail: Option<String>,
) {
    let generation = next_screenshot_notice_generation();
    tauri::async_runtime::spawn(async move {
        run_screenshot_notice(
            app,
            generation,
            target_rect,
            bounds_rect,
            anchor,
            target_label,
            by_label,
            detail,
        )
        .await;
    });
}

/// Execute a validated remote `WindowActionEvent`, honoring the user's `remote_window_control`
/// setting and returning a structured `WindowActionResult` ready for
/// `POST /api/v1/voice/desktop/window/result`.
pub async fn execute_window_action(
    app: Option<AppHandle>,
    event: WindowActionEvent,
    enabled: bool,
) -> WindowActionResult {
    if !enabled {
        return WindowActionResult::err(
            event.id,
            "Remote window control is disabled in desktop settings",
        );
    }

    let action = match event.into_action() {
        Ok(action) => action,
        Err(err) => return WindowActionResult::err(event.id, err),
    };

    let by_label = event
        .from_label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            event
                .from_peer
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .map(ToString::to_string);

    #[cfg(target_os = "linux")]
    {
        linux::execute(app, &event.id, action, by_label).await
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = (app, action, by_label);
        WindowActionResult::err(
            event.id,
            "Remote window control is currently supported on Linux desktops only",
        )
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::collections::HashMap;
    use std::fs::{self, OpenOptions};
    use std::io::{ErrorKind, Read, Write};
    use std::os::fd::AsFd;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use tokio::sync::oneshot;
    use tracing::{debug, info, warn};
    use voxloop_desktop_core::{
        DesktopMonitorInfo, DesktopWindowInfo, KWIN_CALLBACK_INTERFACE, KWIN_CALLBACK_METHOD,
        KWIN_CALLBACK_PATH, KwinCallbackPayload, KwinCallbackTarget, KwinScriptOperation, LaunchPlan,
        PNG_MIME, ScreenshotMode, WindowScreenshotTarget, build_kwin_script, capture_grim_output,
        capture_screenshot, capture_x11_monitor_region, capture_x11_window_by_id,
        decode_qimage_raw_to_rgba, encode_base64, encode_rgba_to_png, match_windows,
        normalize_x11_window_id, parse_kwin_callback_payload, parse_wmctrl_lx_output,
        parse_xprop_active_window, parse_xprop_wm_state, parse_xrandr_monitors,
        resolve_launch_plan, scan_xdg_desktop_entries, select_best_monitor, select_best_window,
        select_close_target, sort_monitors,
    };

    const KWIN_DBUS_DEST: &str = "org.kde.KWin";
    const KWIN_SCRIPTING_PATH: &str = "/Scripting";
    const KWIN_SCRIPTING_IFACE: &str = "org.kde.kwin.Scripting";
    const KWIN_SCRIPT_IFACE: &str = "org.kde.kwin.Script";
    const KWIN_SCREENSHOT2_PATH: &str = "/org/kde/KWin/ScreenShot2";
    const KWIN_SCREENSHOT2_IFACE: &str = "org.kde.KWin.ScreenShot2";
    const KWIN_SCREENSHOT2_DESKTOP_FILE: &str =
        "/usr/share/applications/dev.voxloop.desktop-bin.desktop";
    const KWIN_CALLBACK_TIMEOUT: Duration = Duration::from_secs(2);
    const KWIN_SCREENSHOT2_TIMEOUT: Duration = Duration::from_secs(10);
    const FOCUS_POLL_INTERVAL: Duration = Duration::from_millis(40);
    const FOCUS_POLL_MAX_ATTEMPTS: usize = 15; // 15 * 40ms = 600ms
    const FOCUS_REPAINT_SETTLE_MS: u64 = 60;
    const SCREENSHOT_FILENAME: &str = "screenshot.png";

    static SCRIPT_SEQ: AtomicU64 = AtomicU64::new(0);
    static KBUILDSYCOCA_REFRESHED: AtomicBool = AtomicBool::new(false);

    pub async fn execute(
        app: Option<AppHandle>,
        event_id: &str,
        action: WindowAction,
        by_label: Option<String>,
    ) -> WindowActionResult {
        match action {
            WindowAction::Launch { app } => {
                return match tauri::async_runtime::spawn_blocking(move || launch_application(&app))
                    .await
                {
                    Ok(Ok(message)) => WindowActionResult::ok(event_id, message),
                    Ok(Err(err)) => WindowActionResult::err(event_id, err),
                    Err(err) => WindowActionResult::err(
                        event_id,
                        format!("application launch task failed: {err}"),
                    ),
                };
            }
            WindowAction::ListMonitors => {
                return execute_list_monitors(event_id).await;
            }
            WindowAction::Screenshot { target } => {
                return execute_screenshot(app, event_id, target, by_label).await;
            }
            other => execute_kwin_or_x11(event_id, &other).await,
        }
    }

    fn window_rect(w: &DesktopWindowInfo) -> Option<(i32, i32, u32, u32)> {
        if w.minimized {
            return None;
        }
        let (x, y, width, height) = (w.x?, w.y?, w.width?, w.height?);
        (width > 0 && height > 0).then_some((x, y, width, height))
    }

    fn dims_detail(width: Option<u32>, height: Option<u32>) -> Option<String> {
        width.zip(height).map(|(w, h)| format!("{w}x{h}"))
    }

    fn notify_window_screenshot(
        app: Option<AppHandle>,
        target: &DesktopWindowInfo,
        by_label: Option<String>,
        detail: Option<String>,
    ) {
        let Some(app) = app else {
            return;
        };
        show_screenshot_notice(
            app,
            window_rect(target),
            None,
            ScreenshotNoticeAnchor::WindowTopCenter,
            display_label(target),
            by_label,
            detail,
        );
    }

    fn notify_monitor_screenshot(
        app: Option<AppHandle>,
        monitor: &DesktopMonitorInfo,
        by_label: Option<String>,
        detail: Option<String>,
    ) {
        let Some(app) = app else {
            return;
        };
        let rect = (monitor.x, monitor.y, monitor.width, monitor.height);
        show_screenshot_notice(
            app,
            Some(rect),
            Some(rect),
            ScreenshotNoticeAnchor::ScreenCenter,
            format!("Monitor {}", monitor.name),
            by_label,
            detail,
        );
    }

    fn notify_active_window_screenshot(
        app: Option<AppHandle>,
        by_label: Option<String>,
        detail: Option<String>,
    ) {
        let Some(app) = app else {
            return;
        };
        let generation = next_screenshot_notice_generation();
        tauri::async_runtime::spawn(async move {
            let (target_rect, target_label) = match kwin_list_windows().await {
                Ok(windows) => {
                    if let Some(active) = windows.iter().find(|w| w.active) {
                        (window_rect(active), display_label(active))
                    } else {
                        (None, "Active window".to_string())
                    }
                }
                Err(_) => (None, "Active window".to_string()),
            };
            run_screenshot_notice(
                app,
                generation,
                target_rect,
                None,
                ScreenshotNoticeAnchor::WindowTopCenter,
                target_label,
                by_label,
                detail,
            )
            .await;
        });
    }

    pub(super) async fn position_window_by_title(
        title: &str,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    ) -> Result<(bool, String), String> {
        match run_kwin_script(&KwinScriptOperation::PositionWindowByTitle {
            title: title.to_string(),
            x,
            y,
            width,
            height,
        })
        .await
        {
            Ok(payload) => Ok((payload.ok, payload.message)),
            Err(KwinError::ActionFailed(msg)) | Err(KwinError::Unavailable(msg)) => Err(msg),
        }
    }

    async fn execute_list_monitors(event_id: &str) -> WindowActionResult {
        match list_monitors().await {
            Ok(mut monitors) => {
                sort_monitors(&mut monitors);
                let summary = if monitors.is_empty() {
                    "Listed 0 monitor(s)".to_string()
                } else {
                    let details = monitors
                        .iter()
                        .map(|m| {
                            let orient = if m.portrait || m.height > m.width {
                                "portrait"
                            } else {
                                "landscape"
                            };
                            format!("{} {}x{} ({orient})", m.name, m.width, m.height)
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("Listed {} monitor(s): {details}", monitors.len())
                };
                WindowActionResult::ok_monitors(event_id, summary, monitors)
            }
            Err(err) => WindowActionResult::err(event_id, err),
        }
    }

    async fn execute_screenshot(
        app: Option<AppHandle>,
        event_id: &str,
        target: WindowScreenshotTarget,
        by_label: Option<String>,
    ) -> WindowActionResult {
        let notice_anchor = target.notice_anchor();
        let (mode, label, notice_target) = match target {
            WindowScreenshotTarget::CurrentMonitor => (
                ScreenshotMode::CurrentMonitor,
                "current monitor".to_string(),
                "Current monitor",
            ),
            WindowScreenshotTarget::Monitor { selector } => {
                return execute_monitor_target_screenshot(app, event_id, &selector, by_label).await;
            }
            WindowScreenshotTarget::FullDesktop => (
                ScreenshotMode::FullDesktop,
                "full desktop".to_string(),
                "Full desktop",
            ),
            WindowScreenshotTarget::ActiveWindow => (
                ScreenshotMode::ActiveWindow,
                "active window".to_string(),
                "Active window",
            ),
            WindowScreenshotTarget::Window { query } => {
                return execute_window_target_screenshot(app, event_id, &query, by_label).await;
            }
        };

        let capture_res = tauri::async_runtime::spawn_blocking(move || {
            let shot = capture_screenshot(mode)?;
            let b64 = encode_base64(&shot.png_bytes);
            Ok::<(String, String, Option<u32>, Option<u32>), String>((
                b64,
                shot.mime,
                shot.width,
                shot.height,
            ))
        })
        .await;

        match capture_res {
            Ok(Ok((b64, mime, width, height))) => {
                let detail = dims_detail(width, height);
                match mode {
                    ScreenshotMode::ActiveWindow => {
                        notify_active_window_screenshot(app, by_label, detail);
                    }
                    _ => {
                        if let Some(app_handle) = app {
                            show_screenshot_notice(
                                app_handle,
                                None,
                                None,
                                notice_anchor,
                                notice_target.to_string(),
                                by_label,
                                detail,
                            );
                        }
                    }
                }
                let message = match (width, height) {
                    (Some(w), Some(h)) => format!("Captured screenshot ({label}, {w}x{h})"),
                    _ => format!("Captured screenshot ({label})"),
                };
                WindowActionResult::ok_with_screenshot(
                    event_id,
                    message,
                    b64,
                    mime,
                    SCREENSHOT_FILENAME,
                )
            }
            Ok(Err(err)) => WindowActionResult::err(
                event_id,
                format!("Failed to capture screenshot ({label}): {err}"),
            ),
            Err(err) => {
                WindowActionResult::err(event_id, format!("screenshot capture task failed: {err}"))
            }
        }
    }

    async fn execute_monitor_target_screenshot(
        app: Option<AppHandle>,
        event_id: &str,
        selector: &str,
        by_label: Option<String>,
    ) -> WindowActionResult {
        let mut monitors = match list_monitors().await {
            Ok(monitors) => monitors,
            Err(err) => {
                return WindowActionResult::err(
                    event_id,
                    format!("Failed to discover monitors: {err}"),
                );
            }
        };
        sort_monitors(&mut monitors);

        let monitor = match select_best_monitor(&monitors, selector) {
            Ok(m) => m.clone(),
            Err(err) => return WindowActionResult::err(event_id, err),
        };
        let orient = if monitor.portrait || monitor.height > monitor.width {
            "portrait"
        } else {
            "landscape"
        };

        // 1. Primary (KWin Wayland & X11): pointer-independent background capture via
        //    org.kde.KWin.ScreenShot2.CaptureScreen.
        let screenshot2_err =
            match kwin_capture_screenshot2(KwinScreenShot2Target::Screen(&monitor.name)).await {
                Ok((b64, width, height)) => {
                    notify_monitor_screenshot(
                        app,
                        &monitor,
                        by_label,
                        Some(format!("{width}x{height}")),
                    );
                    let message = format!(
                        "Captured monitor \"{}\" ({width}x{height}, {orient}) in background (independent of pointer)",
                        monitor.name
                    );
                    return WindowActionResult::ok_with_screenshot(
                        event_id,
                        message,
                        b64,
                        PNG_MIME,
                        SCREENSHOT_FILENAME,
                    );
                }
                Err(err) => {
                    debug!(
                        monitor = %monitor.name,
                        error = %err,
                        "KWin ScreenShot2 CaptureScreen unavailable; evaluating pointer-independent fallbacks"
                    );
                    err
                }
            };

        // 2. Secondary (X11 only): pointer-independent root crop via ImageMagick `import`.
        let fallback_err = if !crate::tray::is_wayland_session() {
            let (mx, my, mw, mh) = (monitor.x, monitor.y, monitor.width, monitor.height);
            match tauri::async_runtime::spawn_blocking(move || {
                let shot = capture_x11_monitor_region(mx, my, mw, mh)?;
                let b64 = encode_base64(&shot.png_bytes);
                Ok::<(String, String, Option<u32>, Option<u32>), String>((
                    b64,
                    shot.mime,
                    shot.width,
                    shot.height,
                ))
            })
            .await
            {
                Ok(Ok((b64, mime, width, height))) => {
                    let w = width.unwrap_or(monitor.width);
                    let h = height.unwrap_or(monitor.height);
                    notify_monitor_screenshot(app, &monitor, by_label, Some(format!("{w}x{h}")));
                    let message = format!(
                        "Captured monitor \"{}\" ({w}x{h}, {orient}) in background (independent of pointer)",
                        monitor.name
                    );
                    return WindowActionResult::ok_with_screenshot(
                        event_id,
                        message,
                        b64,
                        mime,
                        SCREENSHOT_FILENAME,
                    );
                }
                Ok(Err(err)) => err,
                Err(err) => format!("X11 monitor region capture task failed: {err}"),
            }
        } else {
            // 3. Secondary (non-KDE Wayland): pointer-independent `grim -o <output>`.
            let output_name = monitor.name.clone();
            match tauri::async_runtime::spawn_blocking(move || {
                let shot = capture_grim_output(&output_name)?;
                let b64 = encode_base64(&shot.png_bytes);
                Ok::<(String, String, Option<u32>, Option<u32>), String>((
                    b64,
                    shot.mime,
                    shot.width,
                    shot.height,
                ))
            })
            .await
            {
                Ok(Ok((b64, mime, width, height))) => {
                    let w = width.unwrap_or(monitor.width);
                    let h = height.unwrap_or(monitor.height);
                    notify_monitor_screenshot(app, &monitor, by_label, Some(format!("{w}x{h}")));
                    let message = format!(
                        "Captured monitor \"{}\" ({w}x{h}, {orient}) in background (independent of pointer)",
                        monitor.name
                    );
                    return WindowActionResult::ok_with_screenshot(
                        event_id,
                        message,
                        b64,
                        mime,
                        SCREENSHOT_FILENAME,
                    );
                }
                Ok(Err(err)) => err,
                Err(err) => format!("grim output capture task failed: {err}"),
            }
        };

        // Never silently fall back to pointer-dependent `spectacle -m` — return an honest error.
        let message = if is_screenshot2_unauthorized_error(&screenshot2_err) {
            format!(
                "Failed to capture monitor \"{}\" independently of pointer: KWin ScreenShot2 unauthorized — install the voxloop .deb package so {} authorizes {} (fallback failed: {fallback_err})",
                monitor.name, KWIN_SCREENSHOT2_DESKTOP_FILE, KWIN_SCREENSHOT2_IFACE
            )
        } else {
            format!(
                "Failed to capture monitor \"{}\" independently of pointer: {screenshot2_err} (fallback failed: {fallback_err})",
                monitor.name
            )
        };
        WindowActionResult::err(event_id, message)
    }

    enum ResolvedScreenshotTarget {
        Kwin(DesktopWindowInfo),
        X11(DesktopWindowInfo),
    }

    async fn resolve_screenshot_target(query: &str) -> Result<ResolvedScreenshotTarget, String> {
        match kwin_list_windows().await {
            Ok(windows) => {
                let target = select_best_window(&windows, query, false)
                    .ok_or_else(|| format!("No open window matching '{}'", query.trim()))?;
                Ok(ResolvedScreenshotTarget::Kwin(target.clone()))
            }
            Err(KwinError::ActionFailed(msg)) => Err(msg),
            Err(KwinError::Unavailable(kwin_err)) => {
                if !crate::tray::is_wayland_session() {
                    debug!(
                        error = %kwin_err,
                        "KWin scripting D-Bus unavailable on X11; resolving target via wmctrl"
                    );
                    let windows = tauri::async_runtime::spawn_blocking(x11_list_windows)
                        .await
                        .map_err(|e| format!("X11 window list task failed: {e}"))?
                        .map_err(|x11_err| {
                            format!("{x11_err} (KWin D-Bus unavailable: {kwin_err})")
                        })?;
                    let target = select_best_window(&windows, query, false)
                        .ok_or_else(|| format!("No open window matching '{}'", query.trim()))?;
                    Ok(ResolvedScreenshotTarget::X11(target.clone()))
                } else {
                    warn!(error = %kwin_err, "KDE KWin scripting D-Bus unavailable on Wayland");
                    Err(format!("KDE KWin window control unavailable: {kwin_err}"))
                }
            }
        }
    }

    async fn execute_window_target_screenshot(
        app: Option<AppHandle>,
        event_id: &str,
        query: &str,
        by_label: Option<String>,
    ) -> WindowActionResult {
        let resolved = match resolve_screenshot_target(query).await {
            Ok(target) => target,
            Err(err) => return WindowActionResult::err(event_id, err),
        };

        match resolved {
            ResolvedScreenshotTarget::Kwin(target) => {
                let label = display_label(&target);

                // 1. Primary (KWin Wayland & X11): background capture via ScreenShot2.CaptureWindow
                match kwin_capture_screenshot2(KwinScreenShot2Target::Window(&target.id)).await {
                    Ok((b64, width, height)) => {
                        notify_window_screenshot(
                            app,
                            &target,
                            by_label,
                            Some(format!("{width}x{height}")),
                        );
                        let message = format!(
                            "Captured screenshot of \"{label}\" ({}) in background (no focus change, {width}x{height})",
                            target.id
                        );
                        return WindowActionResult::ok_with_screenshot(
                            event_id,
                            message,
                            b64,
                            PNG_MIME,
                            SCREENSHOT_FILENAME,
                        );
                    }
                    Err(screenshot2_err) => {
                        debug!(
                            window_id = %target.id,
                            error = %screenshot2_err,
                            "KWin ScreenShot2 CaptureWindow unavailable; evaluating fallbacks"
                        );

                        // 2. Secondary (X11 only, mapped window): direct X11 window-ID capture via import
                        if !crate::tray::is_wayland_session() && !target.minimized {
                            let target_for_x11 = target.clone();
                            let query_for_x11 = query.to_string();
                            if let Ok(Ok((b64, mime, dims))) =
                                tauri::async_runtime::spawn_blocking(move || {
                                    capture_kwin_window_via_x11_id(&target_for_x11, &query_for_x11)
                                })
                                .await
                            {
                                notify_window_screenshot(
                                    app,
                                    &target,
                                    by_label,
                                    dims.map(|(w, h)| format!("{w}x{h}")),
                                );
                                let dims_suffix = dims
                                    .map(|(w, h)| format!(", {w}x{h}"))
                                    .unwrap_or_default();
                                let message = format!(
                                    "Captured screenshot of \"{label}\" ({}) in background via X11 window-ID (no focus change{dims_suffix})",
                                    target.id
                                );
                                return WindowActionResult::ok_with_screenshot(
                                    event_id,
                                    message,
                                    b64,
                                    mime,
                                    SCREENSHOT_FILENAME,
                                );
                            }
                        }

                        // 3. Fallback ONLY: focus target, confirm active window settled,
                        // capture strictly with -a, and restore previous active window/desktop/minimized state.
                        let reason = summarize_screenshot2_error(&screenshot2_err);
                        kwin_focus_and_restore_capture(app, event_id, &target, &reason, by_label)
                            .await
                    }
                }
            }
            ResolvedScreenshotTarget::X11(target) => {
                let label = display_label(&target);

                // Secondary (X11 non-KWin): direct background capture via `import -window <id>`
                let x11_reason = if target.minimized {
                    "target window is minimized".to_string()
                } else {
                    let target_id = target.id.clone();
                    match tauri::async_runtime::spawn_blocking(move || {
                        let shot = capture_x11_window_by_id(&target_id)?;
                        let b64 = encode_base64(&shot.png_bytes);
                        Ok::<(String, String, Option<(u32, u32)>), String>((
                            b64,
                            shot.mime,
                            shot.width.zip(shot.height),
                        ))
                    })
                    .await
                    {
                        Ok(Ok((b64, mime, dims))) => {
                            notify_window_screenshot(
                                app,
                                &target,
                                by_label,
                                dims.map(|(w, h)| format!("{w}x{h}")),
                            );
                            let dims_suffix = dims
                                .map(|(w, h)| format!(", {w}x{h}"))
                                .unwrap_or_default();
                            let message = format!(
                                "Captured screenshot of \"{label}\" ({}) in background via X11 window-ID (no focus change{dims_suffix})",
                                target.id
                            );
                            return WindowActionResult::ok_with_screenshot(
                                event_id,
                                message,
                                b64,
                                mime,
                                SCREENSHOT_FILENAME,
                            );
                        }
                        Ok(Err(err)) => summarize_screenshot2_error(&err),
                        Err(err) => format!("X11 capture task failed: {err}"),
                    }
                };

                x11_focus_and_restore_capture(app, event_id, &target, &x11_reason, by_label).await
            }
        }
    }

    fn capture_kwin_window_via_x11_id(
        target: &DesktopWindowInfo,
        query: &str,
    ) -> Result<(String, String, Option<(u32, u32)>), String> {
        let x11_id = if normalize_x11_window_id(&target.id).is_some() {
            target.id.clone()
        } else {
            let x11_wins = x11_list_windows()?;
            let matched = x11_wins
                .iter()
                .find(|w| {
                    w.title == target.title
                        && w.app.eq_ignore_ascii_case(&target.app)
                })
                .or_else(|| {
                    normalize_x11_window_id(query)
                        .and_then(|_| select_best_window(&x11_wins, query, false))
                })
                .ok_or_else(|| "could not map KWin window to X11 window ID".to_string())?;
            matched.id.clone()
        };
        let shot = capture_x11_window_by_id(&x11_id)?;
        let b64 = encode_base64(&shot.png_bytes);
        Ok((b64, shot.mime, shot.width.zip(shot.height)))
    }

    fn is_screenshot2_unauthorized_error(err: &str) -> bool {
        let lc = err.to_ascii_lowercase();
        lc.contains("noauthorized")
            || lc.contains("notauthorized")
            || lc.contains("not authorized")
            || lc.contains("accessdenied")
    }

    fn summarize_screenshot2_error(err: &str) -> String {
        if is_screenshot2_unauthorized_error(err) {
            return "ScreenShot2 NoAuthorized".to_string();
        }
        let trimmed = err.trim();
        let max_chars = 120;
        if trimmed.chars().count() <= max_chars {
            trimmed.to_string()
        } else {
            let prefix: String = trimmed.chars().take(max_chars).collect();
            format!("{prefix}...")
        }
    }

    fn extract_meta_u32(
        meta: &HashMap<String, zbus::OwnedVariant>,
        key: &str,
    ) -> Result<u32, String> {
        let val = meta
            .get(key)
            .ok_or_else(|| format!("ScreenShot2 response missing '{key}' metadata"))?;
        match &**val {
            zbus::Variant::U32(n) => Ok(*n),
            zbus::Variant::I32(n) => {
                u32::try_from(*n).map_err(|_| format!("ScreenShot2 '{key}' negative value: {n}"))
            }
            zbus::Variant::U64(n) => {
                u32::try_from(*n).map_err(|_| format!("ScreenShot2 '{key}' overflow value: {n}"))
            }
            zbus::Variant::I64(n) => u32::try_from(*n)
                .map_err(|_| format!("ScreenShot2 '{key}' out-of-range value: {n}")),
            other => Err(format!(
                "ScreenShot2 '{key}' had unexpected variant type: {other:?}"
            )),
        }
    }

    #[derive(Clone, Copy)]
    enum KwinScreenShot2Target<'a> {
        Window(&'a str),
        Screen(&'a str),
    }

    async fn kwin_capture_screenshot2_once(
        conn: &zbus::Connection,
        target: KwinScreenShot2Target<'_>,
    ) -> Result<(String, u32, u32), String> {
        let (method, target_arg, include_decoration) = match target {
            KwinScreenShot2Target::Window(window_id) => ("CaptureWindow", window_id, true),
            KwinScreenShot2Target::Screen(screen_name) => ("CaptureScreen", screen_name, false),
        };

        let (mut reader, writer) = std::io::pipe()
            .map_err(|e| format!("failed to create OS pipe for ScreenShot2: {e}"))?;

        // CRITICAL: spawn blocking pipe reader BEFORE invoking D-Bus ScreenShot2 so KWin
        // can never deadlock against the 64 KiB OS pipe buffer while writing pixel data.
        let reader_task = tauri::async_runtime::spawn_blocking(move || {
            let mut raw = Vec::with_capacity(4 * 1024 * 1024);
            reader
                .read_to_end(&mut raw)
                .map_err(|e| format!("failed reading ScreenShot2 pixel pipe: {e}"))?;
            Ok::<Vec<u8>, String>(raw)
        });

        let mut options: HashMap<&str, zbus::Variant<'_>> = HashMap::new();
        if include_decoration {
            options.insert("include-decoration", zbus::Variant::from(true));
        }
        options.insert("include-cursor", zbus::Variant::from(false));
        options.insert("native-resolution", zbus::Variant::from(true));

        let call_res = tokio::time::timeout(
            KWIN_SCREENSHOT2_TIMEOUT,
            conn.call_method(
                Some(KWIN_DBUS_DEST),
                KWIN_SCREENSHOT2_PATH,
                Some(KWIN_SCREENSHOT2_IFACE),
                method,
                &(target_arg, options, zbus::Fd::from(writer.as_fd())),
            ),
        )
        .await;

        // Drop our write end immediately after the D-Bus call finishes so `reader` observes EOF
        // as soon as KWin closes its duplicated write end (or immediately on D-Bus error).
        drop(writer);

        let reply = match call_res {
            Ok(Ok(reply)) => reply,
            Ok(Err(err)) => {
                let _ = reader_task.await;
                return Err(format!("KWin ScreenShot2 {method} failed: {err}"));
            }
            Err(_) => {
                let _ = tokio::time::timeout(Duration::from_millis(500), reader_task).await;
                return Err(format!("Timed out waiting for KWin ScreenShot2 {method}"));
            }
        };

        let meta: HashMap<String, zbus::OwnedVariant> = reply
            .body()
            .deserialize()
            .map_err(|e| format!("failed to deserialize ScreenShot2 metadata: {e}"))?;

        if let Some(val) = meta.get("type")
            && let zbus::Variant::Str(kind) = &**val
            && kind.as_str() != "raw"
        {
            let _ = reader_task.await;
            return Err(format!(
                "KWin ScreenShot2 returned unsupported buffer type '{kind}'"
            ));
        }

        let width = extract_meta_u32(&meta, "width")?;
        let height = extract_meta_u32(&meta, "height")?;
        let stride = extract_meta_u32(&meta, "stride")?;
        let qt_format = extract_meta_u32(&meta, "format")?;

        let raw_bytes = match tokio::time::timeout(KWIN_SCREENSHOT2_TIMEOUT, reader_task).await {
            Ok(Ok(Ok(bytes))) => bytes,
            Ok(Ok(Err(err))) => return Err(err),
            Ok(Err(err)) => return Err(format!("ScreenShot2 reader task panicked: {err}")),
            Err(_) => {
                return Err("Timed out reading pixel bytes from KWin ScreenShot2 pipe".to_string());
            }
        };

        tauri::async_runtime::spawn_blocking(move || {
            let rgba = decode_qimage_raw_to_rgba(&raw_bytes, width, height, stride, qt_format)?;
            let png_bytes = encode_rgba_to_png(&rgba, width, height)?;
            let b64 = encode_base64(&png_bytes);
            Ok::<(String, u32, u32), String>((b64, width, height))
        })
        .await
        .map_err(|e| format!("ScreenShot2 PNG encoding task failed: {e}"))?
    }

    async fn kwin_capture_screenshot2(
        target: KwinScreenShot2Target<'_>,
    ) -> Result<(String, u32, u32), String> {
        let conn = zbus::Connection::session()
            .await
            .map_err(|e| format!("D-Bus session connection failed: {e}"))?;

        match kwin_capture_screenshot2_once(&conn, target).await {
            Ok(result) => Ok(result),
            Err(first_err) => {
                if is_screenshot2_unauthorized_error(&first_err)
                    && Path::new(KWIN_SCREENSHOT2_DESKTOP_FILE).exists()
                    && !KBUILDSYCOCA_REFRESHED.swap(true, Ordering::SeqCst)
                {
                    info!(
                        desktop_file = KWIN_SCREENSHOT2_DESKTOP_FILE,
                        "ScreenShot2 returned NoAuthorized with installed desktop file; running kbuildsycoca6 --noincremental once and retrying"
                    );
                    let _ = tauri::async_runtime::spawn_blocking(|| {
                        let _ = Command::new("kbuildsycoca6")
                            .arg("--noincremental")
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status();
                    })
                    .await;
                    return kwin_capture_screenshot2_once(&conn, target).await;
                }
                Err(first_err)
            }
        }
    }

    async fn kwin_focus_and_restore_capture(
        app: Option<AppHandle>,
        event_id: &str,
        target: &DesktopWindowInfo,
        fallback_reason: &str,
        by_label: Option<String>,
    ) -> WindowActionResult {
        let label = display_label(target);
        let focus_payload = match run_kwin_script(&KwinScriptOperation::FocusAndReportPrevious {
            id: target.id.clone(),
        })
        .await
        {
            Ok(payload) if payload.ok => payload,
            Ok(payload) => return WindowActionResult::err(event_id, payload.message),
            Err(KwinError::ActionFailed(msg)) => return WindowActionResult::err(event_id, msg),
            Err(KwinError::Unavailable(msg)) => {
                return WindowActionResult::err(
                    event_id,
                    format!("KDE KWin window control unavailable: {msg}"),
                );
            }
        };

        let focus_state = focus_payload.focus_state.unwrap_or_default();
        let mut focus_confirmed = focus_state.active_id.as_deref() == Some(target.id.as_str());

        if !focus_confirmed {
            for _ in 0..FOCUS_POLL_MAX_ATTEMPTS {
                tokio::time::sleep(FOCUS_POLL_INTERVAL).await;
                if let Ok(poll) = run_kwin_script(&KwinScriptOperation::GetActiveWindowId).await
                    && poll.ok
                    && poll
                        .focus_state
                        .as_ref()
                        .and_then(|s| s.active_id.as_deref())
                        == Some(target.id.as_str())
                {
                    focus_confirmed = true;
                    break;
                }
            }
        }

        let capture_result = if !focus_confirmed {
            Err(format!(
                "Target window \"{label}\" ({}) did not become active within {}ms; aborted strict capture to avoid capturing the wrong window",
                target.id,
                FOCUS_POLL_INTERVAL.as_millis() * (FOCUS_POLL_MAX_ATTEMPTS as u128)
            ))
        } else {
            tokio::time::sleep(Duration::from_millis(FOCUS_REPAINT_SETTLE_MS)).await;
            match tauri::async_runtime::spawn_blocking(|| {
                let shot = capture_screenshot(ScreenshotMode::StrictActiveWindow)?;
                let b64 = encode_base64(&shot.png_bytes);
                Ok::<(String, String, Option<u32>, Option<u32>), String>((
                    b64,
                    shot.mime,
                    shot.width,
                    shot.height,
                ))
            })
            .await
            {
                Ok(res) => res,
                Err(err) => Err(format!("screenshot capture task failed: {err}")),
            }
        };

        // Always restore minimized state, virtual desktop, and previously active window.
        let restore_op = KwinScriptOperation::RestoreState {
            prev_active_id: focus_state
                .prev_active_id
                .filter(|prev| prev != &target.id),
            prev_desktop_id: focus_state.prev_desktop_id,
            re_minimize_id: if focus_state.target_was_minimized {
                Some(target.id.clone())
            } else {
                None
            },
        };
        if let Err(err) = run_kwin_script(&restore_op).await {
            let err_msg = match err {
                KwinError::Unavailable(m) | KwinError::ActionFailed(m) => m,
            };
            warn!(error = %err_msg, "Failed to restore previous KWin window state after screenshot fallback");
        }

        match capture_result {
            Ok((b64, mime, width, height)) => {
                notify_window_screenshot(app, target, by_label, dims_detail(width, height));
                let dims_suffix = match (width, height) {
                    (Some(w), Some(h)) => format!(", {w}x{h}"),
                    _ => String::new(),
                };
                let message = format!(
                    "Captured screenshot of \"{label}\" ({}) via focus-and-restore fallback ({fallback_reason}{dims_suffix})",
                    target.id
                );
                WindowActionResult::ok_with_screenshot(
                    event_id,
                    message,
                    b64,
                    mime,
                    SCREENSHOT_FILENAME,
                )
            }
            Err(err) => WindowActionResult::err(
                event_id,
                format!(
                    "Failed to capture screenshot of \"{label}\" ({}) via focus-and-restore fallback ({fallback_reason}): {err}",
                    target.id
                ),
            ),
        }
    }

    fn x11_get_active_window_id() -> Option<String> {
        Command::new("xprop")
            .args(["-root", "_NET_ACTIVE_WINDOW"])
            .stdin(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| parse_xprop_active_window(&String::from_utf8_lossy(&o.stdout)))
    }

    async fn x11_focus_and_restore_capture(
        app: Option<AppHandle>,
        event_id: &str,
        target: &DesktopWindowInfo,
        fallback_reason: &str,
        by_label: Option<String>,
    ) -> WindowActionResult {
        let label = display_label(target);
        let target_clone = target.clone();
        let reason_owned = fallback_reason.to_string();

        let res = tauri::async_runtime::spawn_blocking(move || {
            let prev_active = x11_get_active_window_id();
            let target_norm =
                normalize_x11_window_id(&target_clone.id).unwrap_or_else(|| target_clone.id.clone());

            let st = Command::new("wmctrl")
                .args(["-ia", &target_clone.id])
                .stdin(Stdio::null())
                .status()
                .map_err(|e| format!("wmctrl -ia failed: {e}"))?;
            if !st.success() {
                return Err(format!("wmctrl failed to focus '{}'", target_clone.title));
            }

            let mut focus_confirmed = false;
            for _ in 0..FOCUS_POLL_MAX_ATTEMPTS {
                if x11_get_active_window_id().as_deref() == Some(target_norm.as_str()) {
                    focus_confirmed = true;
                    break;
                }
                std::thread::sleep(FOCUS_POLL_INTERVAL);
            }

            let capture_res = if !focus_confirmed {
                Err(format!(
                    "Target window \"{}\" ({}) did not become active within {}ms; aborted strict capture",
                    display_label(&target_clone),
                    target_clone.id,
                    FOCUS_POLL_INTERVAL.as_millis() * (FOCUS_POLL_MAX_ATTEMPTS as u128)
                ))
            } else {
                std::thread::sleep(Duration::from_millis(FOCUS_REPAINT_SETTLE_MS));
                capture_screenshot(ScreenshotMode::StrictActiveWindow).map(|shot| {
                    let b64 = encode_base64(&shot.png_bytes);
                    (b64, shot.mime, shot.width, shot.height)
                })
            };

            // Restore minimized state and previously active X11 window.
            if target_clone.minimized {
                let _ = Command::new("xdotool")
                    .args(["windowminimize", &target_clone.id])
                    .stdin(Stdio::null())
                    .status();
            }
            if let Some(prev) = prev_active.filter(|p| p != &target_norm) {
                let _ = Command::new("wmctrl")
                    .args(["-ia", &prev])
                    .stdin(Stdio::null())
                    .status();
            }

            capture_res
        })
        .await;

        match res {
            Ok(Ok((b64, mime, width, height))) => {
                notify_window_screenshot(app, target, by_label, dims_detail(width, height));
                let dims_suffix = match (width, height) {
                    (Some(w), Some(h)) => format!(", {w}x{h}"),
                    _ => String::new(),
                };
                let message = format!(
                    "Captured screenshot of \"{label}\" ({}) via focus-and-restore fallback ({reason_owned}{dims_suffix})",
                    target.id
                );
                WindowActionResult::ok_with_screenshot(
                    event_id,
                    message,
                    b64,
                    mime,
                    SCREENSHOT_FILENAME,
                )
            }
            Ok(Err(err)) => WindowActionResult::err(
                event_id,
                format!(
                    "Failed to capture screenshot of \"{label}\" ({}) via focus-and-restore fallback ({reason_owned}): {err}",
                    target.id
                ),
            ),
            Err(err) => {
                WindowActionResult::err(event_id, format!("screenshot capture task failed: {err}"))
            }
        }
    }

    async fn execute_kwin_or_x11(event_id: &str, action: &WindowAction) -> WindowActionResult {
        match execute_kwin(action).await {
            Ok(result) => to_action_result(event_id, result),
            Err(KwinError::Unavailable(kwin_err)) => {
                if !crate::tray::is_wayland_session() {
                    debug!(
                        error = %kwin_err,
                        "KWin scripting D-Bus unavailable on X11; falling back to wmctrl/xdotool"
                    );
                    let action_x11 = action.clone();
                    match tauri::async_runtime::spawn_blocking(move || execute_x11(&action_x11))
                        .await
                    {
                        Ok(Ok(payload)) => to_action_result(event_id, payload),
                        Ok(Err(x11_err)) => WindowActionResult::err(
                            event_id,
                            format!("{x11_err} (KWin D-Bus unavailable: {kwin_err})"),
                        ),
                        Err(err) => WindowActionResult::err(
                            event_id,
                            format!("X11 window control task failed: {err}"),
                        ),
                    }
                } else {
                    warn!(error = %kwin_err, "KDE KWin scripting D-Bus unavailable on Wayland");
                    WindowActionResult::err(
                        event_id,
                        format!("KDE KWin window control unavailable: {kwin_err}"),
                    )
                }
            }
            Err(KwinError::ActionFailed(msg)) => WindowActionResult::err(event_id, msg),
        }
    }

    fn to_action_result(event_id: &str, payload: KwinCallbackPayload) -> WindowActionResult {
        if payload.ok {
            if let Some(windows) = payload.windows {
                WindowActionResult::ok_with_windows(event_id, payload.message, windows)
            } else if let Some(monitors) = payload.monitors {
                WindowActionResult::ok_monitors(event_id, payload.message, monitors)
            } else {
                WindowActionResult::ok(event_id, payload.message)
            }
        } else {
            WindowActionResult::err(event_id, payload.message)
        }
    }

    enum KwinError {
        Unavailable(String),
        ActionFailed(String),
    }

    struct KwinCallbackReceiver {
        expected_token: String,
        tx: Mutex<Option<oneshot::Sender<String>>>,
    }

    #[zbus::interface(name = "dev.voxloop.WindowControlCallback")]
    impl KwinCallbackReceiver {
        #[zbus(name = "Report")]
        async fn report(&self, token: String, payload: String) {
            if token != self.expected_token {
                return;
            }
            if let Ok(mut guard) = self.tx.lock() {
                if let Some(sender) = guard.take() {
                    let _ = sender.send(payload);
                }
            }
        }
    }

    struct TempScriptFile {
        path: PathBuf,
    }

    impl TempScriptFile {
        fn create(contents: &str) -> Result<Self, String> {
            let base_dir = std::env::var_os("XDG_RUNTIME_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .unwrap_or_else(std::env::temp_dir);

            let pid = std::process::id();
            let seq = SCRIPT_SEQ.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = base_dir.join(format!("voxloop-kwin-{pid}-{nanos}-{seq}.js"));

            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .map_err(|e| format!("failed to create transient KWin script {}: {e}", path.display()))?;
            file.write_all(contents.as_bytes())
                .map_err(|e| format!("failed to write transient KWin script: {e}"))?;
            file.flush()
                .map_err(|e| format!("failed to flush transient KWin script: {e}"))?;

            Ok(Self { path })
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempScriptFile {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.path);
        }
    }

    async fn run_kwin_script(op: &KwinScriptOperation) -> Result<KwinCallbackPayload, KwinError> {
        let seq = SCRIPT_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let token = format!("vl-{pid}-{seq}");
        let plugin_name = format!("voxloop_wc_{pid}_{seq}");

        let (tx, rx) = oneshot::channel::<String>();
        let receiver = KwinCallbackReceiver {
            expected_token: token.clone(),
            tx: Mutex::new(Some(tx)),
        };

        let conn = zbus::connection::Builder::session()
            .serve_at(KWIN_CALLBACK_PATH, receiver)
            .build()
            .await
            .map_err(|e| KwinError::Unavailable(format!("D-Bus session connection failed: {e}")))?;

        let bus_name = conn
            .unique_name()
            .ok_or_else(|| {
                KwinError::Unavailable("D-Bus connection has no unique bus name".to_string())
            })?
            .as_str()
            .to_string();

        let cb = KwinCallbackTarget {
            bus_name: &bus_name,
            object_path: KWIN_CALLBACK_PATH,
            interface: KWIN_CALLBACK_INTERFACE,
            method: KWIN_CALLBACK_METHOD,
            token: &token,
        };
        let script_source = build_kwin_script(op, &cb);
        let temp_file = TempScriptFile::create(&script_source)
            .map_err(KwinError::ActionFailed)?;
        let script_path_str = temp_file.path().to_string_lossy().to_string();

        let load_reply = conn
            .call_method(
                Some(KWIN_DBUS_DEST),
                KWIN_SCRIPTING_PATH,
                Some(KWIN_SCRIPTING_IFACE),
                "loadScript",
                &(script_path_str.as_str(), plugin_name.as_str()),
            )
            .await
            .map_err(|e| {
                KwinError::Unavailable(format!("org.kde.KWin /Scripting loadScript failed: {e}"))
            })?;

        let script_id: i32 = load_reply.body().deserialize().map_err(|e| {
            KwinError::ActionFailed(format!("invalid script id returned by KWin loadScript: {e}"))
        })?;

        if script_id < 0 {
            let _ = unload_kwin_script(&conn, &plugin_name).await;
            return Err(KwinError::ActionFailed(format!(
                "KWin loadScript rejected script (id {script_id})"
            )));
        }

        let script_obj_path = format!("/Scripting/Script{script_id}");
        let run_res = conn
            .call_method(
                Some(KWIN_DBUS_DEST),
                script_obj_path.as_str(),
                Some(KWIN_SCRIPT_IFACE),
                "run",
                &(),
            )
            .await;

        let callback_res = match run_res {
            Ok(_) => match tokio::time::timeout(KWIN_CALLBACK_TIMEOUT, rx).await {
                Ok(Ok(raw_json)) => parse_kwin_callback_payload(&raw_json)
                    .map_err(KwinError::ActionFailed),
                Ok(Err(_)) => Err(KwinError::ActionFailed(
                    "KWin callback channel closed before reporting".to_string(),
                )),
                Err(_) => Err(KwinError::ActionFailed(
                    "Timed out waiting for KWin script callback".to_string(),
                )),
            },
            Err(e) => Err(KwinError::ActionFailed(format!(
                "KWin script run() failed on {script_obj_path}: {e}"
            ))),
        };

        let _ = unload_kwin_script(&conn, &plugin_name).await;
        drop(temp_file);
        callback_res
    }

    async fn unload_kwin_script(conn: &zbus::Connection, plugin_name: &str) {
        let _ = conn
            .call_method(
                Some(KWIN_DBUS_DEST),
                KWIN_SCRIPTING_PATH,
                Some(KWIN_SCRIPTING_IFACE),
                "unloadScript",
                &(plugin_name,),
            )
            .await;
    }

    async fn kwin_list_windows() -> Result<Vec<DesktopWindowInfo>, KwinError> {
        let payload = run_kwin_script(&KwinScriptOperation::List).await?;
        if !payload.ok {
            return Err(KwinError::ActionFailed(payload.message));
        }
        Ok(payload.windows.unwrap_or_default())
    }

    async fn kwin_list_monitors() -> Result<Vec<DesktopMonitorInfo>, KwinError> {
        let payload = run_kwin_script(&KwinScriptOperation::ListMonitors).await?;
        if !payload.ok {
            return Err(KwinError::ActionFailed(payload.message));
        }
        let mut monitors = payload.monitors.unwrap_or_default();
        sort_monitors(&mut monitors);
        Ok(monitors)
    }

    fn x11_list_monitors() -> Result<Vec<DesktopMonitorInfo>, String> {
        let output = Command::new("xrandr")
            .arg("--query")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("failed to run xrandr --query: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "xrandr --query failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut monitors = parse_xrandr_monitors(&stdout);
        sort_monitors(&mut monitors);
        Ok(monitors)
    }

    pub(super) async fn list_monitors() -> Result<Vec<DesktopMonitorInfo>, String> {
        match kwin_list_monitors().await {
            Ok(monitors) if !monitors.is_empty() => Ok(monitors),
            Ok(_) => {
                if let Ok(Ok(xrandr_mons)) =
                    tauri::async_runtime::spawn_blocking(x11_list_monitors).await
                    && !xrandr_mons.is_empty()
                {
                    return Ok(xrandr_mons);
                }
                Ok(Vec::new())
            }
            Err(KwinError::ActionFailed(msg)) => {
                debug!(
                    error = %msg,
                    "KWin list_monitors failed; falling back to xrandr --query"
                );
                match tauri::async_runtime::spawn_blocking(x11_list_monitors).await {
                    Ok(Ok(mons)) if !mons.is_empty() => Ok(mons),
                    _ => Err(msg),
                }
            }
            Err(KwinError::Unavailable(kwin_err)) => {
                debug!(
                    error = %kwin_err,
                    "KWin scripting D-Bus unavailable; falling back to xrandr --query"
                );
                match tauri::async_runtime::spawn_blocking(x11_list_monitors).await {
                    Ok(Ok(mons)) => Ok(mons),
                    Ok(Err(x11_err)) => {
                        Err(format!("{x11_err} (KWin D-Bus unavailable: {kwin_err})"))
                    }
                    Err(err) => Err(format!("monitor list task failed: {err}")),
                }
            }
        }
    }

    async fn execute_kwin(action: &WindowAction) -> Result<KwinCallbackPayload, KwinError> {
        match action {
            WindowAction::List => run_kwin_script(&KwinScriptOperation::List).await,
            WindowAction::MinimizeAll => run_kwin_script(&KwinScriptOperation::MinimizeAll).await,
            WindowAction::RestoreAll => run_kwin_script(&KwinScriptOperation::RestoreAll).await,
            WindowAction::Focus { query } => {
                let windows = kwin_list_windows().await?;
                let Some(target) = select_best_window(&windows, query, false) else {
                    return Err(KwinError::ActionFailed(format!(
                        "No open window matching '{query}'"
                    )));
                };
                run_kwin_script(&KwinScriptOperation::FocusById(target.id.clone())).await
            }
            WindowAction::Minimize { query } => {
                let windows = kwin_list_windows().await?;
                let matches = match_windows(&windows, query, false);
                if matches.is_empty() {
                    return Err(KwinError::ActionFailed(format!(
                        "No open window matching '{query}'"
                    )));
                }
                let ids: Vec<String> = matches.into_iter().map(|w| w.id.clone()).collect();
                run_kwin_script(&KwinScriptOperation::MinimizeByIds(ids)).await
            }
            WindowAction::Maximize { query } => {
                let windows = kwin_list_windows().await?;
                let Some(target) = select_best_window(&windows, query, false) else {
                    return Err(KwinError::ActionFailed(format!(
                        "No open window matching '{query}'"
                    )));
                };
                run_kwin_script(&KwinScriptOperation::MaximizeToggleById(target.id.clone())).await
            }
            WindowAction::Close { query } => {
                let windows = kwin_list_windows().await?;
                let target =
                    select_close_target(&windows, query).map_err(KwinError::ActionFailed)?;
                run_kwin_script(&KwinScriptOperation::CloseById(target.id.clone())).await
            }
            WindowAction::ListMonitors
            | WindowAction::Launch { .. }
            | WindowAction::Screenshot { .. } => {
                unreachable!("ListMonitors, Launch, and Screenshot are handled before KWin")
            }
        }
    }

    fn x11_list_windows() -> Result<Vec<DesktopWindowInfo>, String> {
        let output = Command::new("wmctrl")
            .arg("-lx")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("failed to run wmctrl -lx: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "wmctrl -lx failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);

        let active_id = Command::new("xprop")
            .args(["-root", "_NET_ACTIVE_WINDOW"])
            .stdin(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| parse_xprop_active_window(&String::from_utf8_lossy(&o.stdout)));

        let mut states = HashMap::new();
        for line in stdout.lines() {
            if let Some(raw_id) = line.split_whitespace().next() {
                if let Some(norm_id) = normalize_x11_window_id(raw_id) {
                    if let Ok(prop) = Command::new("xprop")
                        .args(["-id", &norm_id, "_NET_WM_STATE"])
                        .stdin(Stdio::null())
                        .output()
                    {
                        if prop.status.success() {
                            states.insert(
                                norm_id,
                                parse_xprop_wm_state(&String::from_utf8_lossy(&prop.stdout)),
                            );
                        }
                    }
                }
            }
        }

        Ok(parse_wmctrl_lx_output(
            &stdout,
            active_id.as_deref(),
            &states,
        ))
    }

    fn execute_x11(action: &WindowAction) -> Result<KwinCallbackPayload, String> {
        match action {
            WindowAction::List => {
                let windows = x11_list_windows()?;
                let count = windows.len();
                Ok(KwinCallbackPayload {
                    ok: true,
                    message: format!("Listed {count} window(s)"),
                    windows: Some(windows),
                    monitors: None,
                    focus_state: None,
                })
            }
            WindowAction::MinimizeAll => {
                let windows = x11_list_windows()?;
                let mut count = 0usize;
                let mut xdotool_missing = false;
                for w in windows.iter().filter(|w| !w.minimized) {
                    match Command::new("xdotool")
                        .args(["windowminimize", &w.id])
                        .stdin(Stdio::null())
                        .status()
                    {
                        Ok(st) if st.success() => count += 1,
                        Ok(_) => {}
                        Err(err) if err.kind() == ErrorKind::NotFound => {
                            xdotool_missing = true;
                            break;
                        }
                        Err(err) => return Err(format!("xdotool windowminimize failed: {err}")),
                    }
                }
                if xdotool_missing {
                    let st = Command::new("wmctrl")
                        .args(["-k", "on"])
                        .stdin(Stdio::null())
                        .status()
                        .map_err(|e| format!("wmctrl -k on failed: {e}"))?;
                    if !st.success() {
                        return Err("wmctrl -k on returned non-zero status".to_string());
                    }
                    return Ok(KwinCallbackPayload {
                        ok: true,
                        message: "Showing desktop (wmctrl)".to_string(),
                        windows: None,
                        monitors: None,
                        focus_state: None,
                    });
                }
                Ok(KwinCallbackPayload {
                    ok: true,
                    message: if count > 0 {
                        format!("Minimized {count} window(s)")
                    } else {
                        "All windows are already minimized".to_string()
                    },
                    windows: None,
                    monitors: None,
                    focus_state: None,
                })
            }
            WindowAction::RestoreAll => {
                let _ = Command::new("wmctrl")
                    .args(["-k", "off"])
                    .stdin(Stdio::null())
                    .status();
                let windows = x11_list_windows()?;
                let mut count = 0usize;
                for w in windows.iter().filter(|w| w.minimized) {
                    let restored = Command::new("xdotool")
                        .args(["windowmap", &w.id])
                        .stdin(Stdio::null())
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false)
                        || Command::new("wmctrl")
                            .args(["-ia", &w.id])
                            .stdin(Stdio::null())
                            .status()
                            .map(|s| s.success())
                            .unwrap_or(false);
                    if restored {
                        count += 1;
                    }
                }
                Ok(KwinCallbackPayload {
                    ok: true,
                    message: if count > 0 {
                        format!("Restored {count} window(s)")
                    } else {
                        "Restored desktop".to_string()
                    },
                    windows: None,
                    monitors: None,
                    focus_state: None,
                })
            }
            WindowAction::Focus { query } => {
                let windows = x11_list_windows()?;
                let target = select_best_window(&windows, query, false)
                    .ok_or_else(|| format!("No open window matching '{query}'"))?;
                let st = Command::new("wmctrl")
                    .args(["-ia", &target.id])
                    .stdin(Stdio::null())
                    .status()
                    .map_err(|e| format!("wmctrl -ia failed: {e}"))?;
                if !st.success() {
                    return Err(format!("wmctrl failed to focus '{}'", target.title));
                }
                Ok(KwinCallbackPayload {
                    ok: true,
                    message: format!("Focused {}", display_label(target)),
                    windows: None,
                    monitors: None,
                    focus_state: None,
                })
            }
            WindowAction::Minimize { query } => {
                let windows = x11_list_windows()?;
                let matches = match_windows(&windows, query, false);
                if matches.is_empty() {
                    return Err(format!("No open window matching '{query}'"));
                }
                let mut count = 0usize;
                for target in &matches {
                    if target.minimized {
                        continue;
                    }
                    let st = Command::new("xdotool")
                        .args(["windowminimize", &target.id])
                        .stdin(Stdio::null())
                        .status()
                        .map_err(|e| format!("xdotool windowminimize failed: {e}"))?;
                    if st.success() {
                        count += 1;
                    }
                }
                Ok(KwinCallbackPayload {
                    ok: true,
                    message: if count == 1 {
                        format!("Minimized {}", display_label(matches[0]))
                    } else if count > 1 {
                        format!("Minimized {count} window(s)")
                    } else {
                        "Matching window(s) already minimized".to_string()
                    },
                    windows: None,
                    monitors: None,
                    focus_state: None,
                })
            }
            WindowAction::Maximize { query } => {
                let windows = x11_list_windows()?;
                let target = select_best_window(&windows, query, false)
                    .ok_or_else(|| format!("No open window matching '{query}'"))?;
                let label = display_label(target);
                if target.minimized {
                    let _ = Command::new("wmctrl")
                        .args(["-ia", &target.id])
                        .stdin(Stdio::null())
                        .status();
                }
                let (op_flag, verb) = if !target.minimized && target.maximized {
                    ("remove,maximized_vert,maximized_horz", "Restored")
                } else {
                    ("add,maximized_vert,maximized_horz", "Maximized")
                };
                let st = Command::new("wmctrl")
                    .args(["-ir", &target.id, "-b", op_flag])
                    .stdin(Stdio::null())
                    .status()
                    .map_err(|e| format!("wmctrl maximize failed: {e}"))?;
                if !st.success() {
                    return Err(format!("wmctrl failed to change maximize state for '{label}'"));
                }
                Ok(KwinCallbackPayload {
                    ok: true,
                    message: format!("{verb} {label}"),
                    windows: None,
                    monitors: None,
                    focus_state: None,
                })
            }
            WindowAction::Close { query } => {
                let windows = x11_list_windows()?;
                let target = select_close_target(&windows, query)?;
                let label = display_label(target);
                let st = Command::new("wmctrl")
                    .args(["-ic", &target.id])
                    .stdin(Stdio::null())
                    .status()
                    .map_err(|e| format!("wmctrl -ic failed: {e}"))?;
                if !st.success() {
                    return Err(format!("wmctrl failed to close '{label}'"));
                }
                Ok(KwinCallbackPayload {
                    ok: true,
                    message: format!("Closed {label}"),
                    windows: None,
                    monitors: None,
                    focus_state: None,
                })
            }
            WindowAction::ListMonitors
            | WindowAction::Launch { .. }
            | WindowAction::Screenshot { .. } => {
                unreachable!("ListMonitors, Launch, and Screenshot are handled before X11")
            }
        }
    }

    fn display_label(w: &DesktopWindowInfo) -> String {
        let title = w.title.trim();
        if !title.is_empty() {
            title.to_string()
        } else if !w.app.trim().is_empty() {
            w.app.trim().to_string()
        } else {
            "window".to_string()
        }
    }

    fn launch_application(query: &str) -> Result<String, String> {
        let entries = scan_xdg_desktop_entries();
        let plan = resolve_launch_plan(query, &entries)?;

        match plan {
            LaunchPlan::DesktopEntry {
                desktop_id,
                path,
                display_name,
            } => {
                // Prefer gtk-launch by desktop ID, falling back to kioclient exec <path>.
                match Command::new("gtk-launch")
                    .arg(&desktop_id)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    Ok(_) => {
                        info!(desktop_id = %desktop_id, "Launched desktop application via gtk-launch");
                        Ok(format!("Launched {display_name}"))
                    }
                    Err(err) if err.kind() == ErrorKind::NotFound => {
                        Command::new("kioclient")
                            .arg("exec")
                            .arg(&path)
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .spawn()
                            .map_err(|e| format!("failed to launch '{display_name}' via kioclient: {e}"))?;
                        info!(path = %path.display(), "Launched desktop application via kioclient");
                        Ok(format!("Launched {display_name}"))
                    }
                    Err(err) => Err(format!("failed to launch '{display_name}': {err}")),
                }
            }
            LaunchPlan::AllowlistedBinary { command } => {
                Command::new(command)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|e| format!("failed to launch '{command}': {e}"))?;
                info!(command = command, "Launched allowlisted desktop application");
                Ok(format!("Launched {command}"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxloop_desktop_core::WindowActionKind;

    fn sample_event(action: WindowActionKind, query: Option<&str>) -> WindowActionEvent {
        WindowActionEvent {
            id: "wact-test-1".to_string(),
            action,
            target_device: "linux-test".to_string(),
            query: query.map(ToString::to_string),
            from_peer: None,
            from_label: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    #[tokio::test]
    async fn disabled_setting_blocks_execution_cleanly() {
        let res =
            execute_window_action(None, sample_event(WindowActionKind::List, None), false).await;
        assert!(!res.ok);
        assert_eq!(res.id, "wact-test-1");
        assert!(res.message.contains("disabled"));
        assert!(res.windows.is_none());

        let shot_res =
            execute_window_action(None, sample_event(WindowActionKind::Screenshot, None), false)
                .await;
        assert!(!shot_res.ok);
        assert_eq!(shot_res.id, "wact-test-1");
        assert!(shot_res.message.contains("disabled"));
        assert!(shot_res.screenshot_base64.is_none());
        assert!(shot_res.screenshot_mime.is_none());
        assert!(shot_res.screenshot_filename.is_none());
        assert!(shot_res.attachment_id.is_none());

        let mon_res = execute_window_action(
            None,
            sample_event(WindowActionKind::ListMonitors, None),
            false,
        )
        .await;
        assert!(!mon_res.ok);
        assert_eq!(mon_res.id, "wact-test-1");
        assert!(mon_res.message.contains("disabled"));
        assert!(mon_res.monitors.is_none());
    }

    #[tokio::test]
    async fn invalid_event_returns_structured_error_result() {
        let res =
            execute_window_action(None, sample_event(WindowActionKind::Focus, Some("   ")), true)
                .await;
        assert!(!res.ok);
        assert_eq!(res.id, "wact-test-1");
        assert!(res.message.contains("requires a non-empty query"));

        let shot_ctrl = execute_window_action(
            None,
            sample_event(WindowActionKind::Screenshot, Some("fire\nfox")),
            true,
        )
        .await;
        assert!(!shot_ctrl.ok);
        assert!(shot_ctrl.message.contains("control characters"));
        assert!(shot_ctrl.screenshot_base64.is_none());
    }

    #[tokio::test]
    async fn rejects_shell_injection_in_launch_action() {
        let res = execute_window_action(
            None,
            sample_event(WindowActionKind::Launch, Some("firefox; rm -rf /")),
            true,
        )
        .await;
        assert!(!res.ok);
        assert!(res.message.contains("disallowed character"));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "requires live KDE Plasma 6 KWin session on D-Bus"]
    async fn live_kwin_list_windows_smoke() {
        let res =
            execute_window_action(None, sample_event(WindowActionKind::List, None), true).await;
        assert!(res.ok, "expected live KWin list to succeed, got: {}", res.message);
        let windows = res.windows.expect("list must return windows array");
        println!("Live KWin listed {} user window(s): {:?}", windows.len(), windows);
    }
}
