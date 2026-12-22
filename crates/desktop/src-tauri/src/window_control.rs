//! Remote desktop window control executor for VoxLoop Desktop.
//!
//! Primary Linux backend uses KDE Plasma 6 KWin scripting over D-Bus (`org.kde.KWin /Scripting`)
//! via `zbus` with a pure in-memory `callDBus` callback (zero temp output files, works on both
//! Wayland and X11). Falls back to X11 `wmctrl`/`xdotool` when KWin D-Bus is unavailable on X11.

#[cfg(target_os = "linux")]
use voxloop_desktop_core::WindowAction;
use voxloop_desktop_core::{WindowActionEvent, WindowActionResult};

/// Execute a validated remote `WindowActionEvent`, honoring the user's `remote_window_control`
/// setting and returning a structured `WindowActionResult` ready for
/// `POST /api/v1/voice/desktop/window/result`.
pub async fn execute_window_action(event: WindowActionEvent, enabled: bool) -> WindowActionResult {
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

    #[cfg(target_os = "linux")]
    {
        linux::execute(&event.id, action).await
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = action;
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
    use std::io::{ErrorKind, Write};
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use tokio::sync::oneshot;
    use tracing::{debug, info, warn};
    use voxloop_desktop_core::{
        DesktopWindowInfo, KWIN_CALLBACK_INTERFACE, KWIN_CALLBACK_METHOD, KWIN_CALLBACK_PATH,
        KwinCallbackPayload, KwinCallbackTarget, KwinScriptOperation, LaunchPlan, ScreenshotMode,
        WindowScreenshotTarget, build_kwin_script, capture_screenshot, encode_base64,
        match_windows, normalize_x11_window_id, parse_kwin_callback_payload,
        parse_wmctrl_lx_output, parse_xprop_active_window, parse_xprop_wm_state,
        resolve_launch_plan, scan_xdg_desktop_entries, select_best_window, select_close_target,
    };

    const KWIN_DBUS_DEST: &str = "org.kde.KWin";
    const KWIN_SCRIPTING_PATH: &str = "/Scripting";
    const KWIN_SCRIPTING_IFACE: &str = "org.kde.kwin.Scripting";
    const KWIN_SCRIPT_IFACE: &str = "org.kde.kwin.Script";
    const KWIN_CALLBACK_TIMEOUT: Duration = Duration::from_secs(2);
    const SCREENSHOT_FOCUS_SETTLE_MS: u64 = 220;
    const SCREENSHOT_FILENAME: &str = "screenshot.png";

    static SCRIPT_SEQ: AtomicU64 = AtomicU64::new(0);

    pub async fn execute(event_id: &str, action: WindowAction) -> WindowActionResult {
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
            WindowAction::Screenshot { target } => {
                return execute_screenshot(event_id, target).await;
            }
            other => execute_kwin_or_x11(event_id, &other).await,
        }
    }

    async fn execute_screenshot(
        event_id: &str,
        target: WindowScreenshotTarget,
    ) -> WindowActionResult {
        let (mode, label) = match target {
            WindowScreenshotTarget::CurrentMonitor => {
                (ScreenshotMode::CurrentMonitor, "current monitor".to_string())
            }
            WindowScreenshotTarget::FullDesktop => {
                (ScreenshotMode::FullDesktop, "full desktop".to_string())
            }
            WindowScreenshotTarget::ActiveWindow => {
                (ScreenshotMode::ActiveWindow, "active window".to_string())
            }
            WindowScreenshotTarget::Window { query } => {
                let focus_res =
                    execute_kwin_or_x11(event_id, &WindowAction::Focus { query: query.clone() })
                        .await;
                if !focus_res.ok {
                    return focus_res;
                }
                tokio::time::sleep(Duration::from_millis(SCREENSHOT_FOCUS_SETTLE_MS)).await;
                let focused_label = focus_res
                    .message
                    .strip_prefix("Focused ")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&query)
                    .to_string();
                (ScreenshotMode::ActiveWindow, focused_label)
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
            Ok(Err(err)) => {
                WindowActionResult::err(event_id, format!("Failed to capture screenshot ({label}): {err}"))
            }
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
            WindowAction::Launch { .. } | WindowAction::Screenshot { .. } => {
                unreachable!("Launch and Screenshot are handled before KWin")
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
                })
            }
            WindowAction::Launch { .. } | WindowAction::Screenshot { .. } => {
                unreachable!("Launch and Screenshot are handled before X11")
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
            created_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    #[tokio::test]
    async fn disabled_setting_blocks_execution_cleanly() {
        let res = execute_window_action(sample_event(WindowActionKind::List, None), false).await;
        assert!(!res.ok);
        assert_eq!(res.id, "wact-test-1");
        assert!(res.message.contains("disabled"));
        assert!(res.windows.is_none());

        let shot_res =
            execute_window_action(sample_event(WindowActionKind::Screenshot, None), false).await;
        assert!(!shot_res.ok);
        assert_eq!(shot_res.id, "wact-test-1");
        assert!(shot_res.message.contains("disabled"));
        assert!(shot_res.screenshot_base64.is_none());
        assert!(shot_res.screenshot_mime.is_none());
        assert!(shot_res.screenshot_filename.is_none());
        assert!(shot_res.attachment_id.is_none());
    }

    #[tokio::test]
    async fn invalid_event_returns_structured_error_result() {
        let res = execute_window_action(sample_event(WindowActionKind::Focus, Some("   ")), true)
            .await;
        assert!(!res.ok);
        assert_eq!(res.id, "wact-test-1");
        assert!(res.message.contains("requires a non-empty query"));

        let shot_ctrl = execute_window_action(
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
        let res = execute_window_action(sample_event(WindowActionKind::List, None), true).await;
        assert!(res.ok, "expected live KWin list to succeed, got: {}", res.message);
        let windows = res.windows.expect("list must return windows array");
        println!("Live KWin listed {} user window(s): {:?}", windows.len(), windows);
    }
}
