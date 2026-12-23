//! Pure-Rust remote desktop window control protocol, window matching, KDE Plasma 6 KWin JS
//! script generation, X11 `wmctrl`/`xprop` parsers, and safe application launch resolution.
//!
//! Designed to stay 100% headless-testable with zero GTK/Tauri/D-Bus crate dependencies;
//! runtime D-Bus and process execution live in `voxloop-desktop` (`src-tauri/src/window_control.rs`).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// SSE event name emitted by the VoxLoop server on `GET /api/v1/voice/stream`.
pub const WINDOW_ACTION_SSE_EVENT: &str = "window_action";

/// HTTP path where the desktop client posts synchronous/async action results.
pub const WINDOW_ACTION_RESULT_PATH: &str = "/api/v1/voice/desktop/window/result";

/// D-Bus object path registered temporarily on the VoxLoop desktop connection to receive
/// in-memory `callDBus(...)` replies from transient KWin scripts.
pub const KWIN_CALLBACK_PATH: &str = "/dev/voxloop/WindowControlCallback";

/// D-Bus interface name for the transient KWin script callback receiver.
pub const KWIN_CALLBACK_INTERFACE: &str = "dev.voxloop.WindowControlCallback";

/// D-Bus method name invoked by KWin scripts via `callDBus(...)`.
pub const KWIN_CALLBACK_METHOD: &str = "Report";

/// Maximum allowed length (in Unicode scalar values) for a window query or app launch target.
pub const MAX_WINDOW_QUERY_CHARS: usize = 256;

/// Maximum allowed length (in Unicode scalar values) for an application launch target.
pub const MAX_LAUNCH_APP_CHARS: usize = 128;

/// Allowlisted desktop applications that may be launched directly by binary name when no
/// matching `.desktop` application entry is found. Excludes shells, interpreters, and system tools.
pub const ALLOWLISTED_LAUNCH_COMMANDS: &[&str] = &[
    "1password",
    "alacritty",
    "bitwarden",
    "brave-browser",
    "chromium",
    "chromium-browser",
    "code",
    "cursor",
    "discord",
    "dolphin",
    "element-desktop",
    "firefox",
    "ghostty",
    "gimp",
    "gnome-terminal",
    "google-chrome",
    "gwenview",
    "inkscape",
    "kate",
    "keepassxc",
    "kitty",
    "konsole",
    "kwrite",
    "libreoffice",
    "nautilus",
    "obsidian",
    "okular",
    "signal-desktop",
    "slack",
    "spectacle",
    "spotify",
    "systemsettings",
    "telegram-desktop",
    "thunderbird",
    "vlc",
    "wezterm",
];

/// Wire-level action discriminator in `WindowActionEvent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowActionKind {
    MinimizeAll,
    RestoreAll,
    Focus,
    Minimize,
    Maximize,
    Close,
    List,
    Launch,
    Screenshot,
}

impl WindowActionKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MinimizeAll => "minimize_all",
            Self::RestoreAll => "restore_all",
            Self::Focus => "focus",
            Self::Minimize => "minimize",
            Self::Maximize => "maximize",
            Self::Close => "close",
            Self::List => "list",
            Self::Launch => "launch",
            Self::Screenshot => "screenshot",
        }
    }

    pub const fn requires_query(self) -> bool {
        matches!(
            self,
            Self::Focus | Self::Minimize | Self::Maximize | Self::Close | Self::Launch
        )
    }
}

impl fmt::Display for WindowActionKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for WindowActionKind {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "minimize_all" => Ok(Self::MinimizeAll),
            "restore_all" => Ok(Self::RestoreAll),
            "focus" => Ok(Self::Focus),
            "minimize" => Ok(Self::Minimize),
            "maximize" => Ok(Self::Maximize),
            "close" => Ok(Self::Close),
            "list" => Ok(Self::List),
            "launch" => Ok(Self::Launch),
            "screenshot" => Ok(Self::Screenshot),
            other => Err(format!(
                "unsupported window action '{other}' (expected minimize_all, restore_all, focus, minimize, maximize, close, list, launch, or screenshot)"
            )),
        }
    }
}

/// Target classification for a remote `WindowAction::Screenshot` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowScreenshotTarget {
    /// Capture the current monitor (`None`, empty, `"monitor"`, or `"screen"`).
    CurrentMonitor,
    /// Capture all monitors / full desktop (`"full"`, `"all"`, or `"desktop"`).
    FullDesktop,
    /// Capture the currently active window (`"active"` or `"current"`).
    ActiveWindow,
    /// Capture a specific window matched by stable window ID, app name, or title.
    Window { query: String },
}

/// Classify an optional `"screenshot"` action query into a `WindowScreenshotTarget`.
pub fn classify_screenshot_target(query: Option<&str>) -> WindowScreenshotTarget {
    let trimmed = query.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        return WindowScreenshotTarget::CurrentMonitor;
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "monitor" | "screen" => WindowScreenshotTarget::CurrentMonitor,
        "full" | "all" | "desktop" => WindowScreenshotTarget::FullDesktop,
        "active" | "current" => WindowScreenshotTarget::ActiveWindow,
        _ => WindowScreenshotTarget::Window {
            query: trimmed.to_string(),
        },
    }
}

/// Typed remote window action after validating a `WindowActionEvent`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowAction {
    MinimizeAll,
    RestoreAll,
    Focus { query: String },
    Minimize { query: String },
    Maximize { query: String },
    Close { query: String },
    List,
    Launch { app: String },
    Screenshot { target: WindowScreenshotTarget },
}

/// SSE event payload delivered for `event: window_action` on `GET /api/v1/voice/stream`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowActionEvent {
    pub id: String,
    pub action: WindowActionKind,
    pub target_device: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_peer: Option<String>,
    pub created_at: String,
}

impl WindowActionEvent {
    /// Validate and convert this wire event into a typed `WindowAction`.
    pub fn into_action(&self) -> Result<WindowAction, String> {
        let query = self
            .query
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if let Some(q) = query {
            if q.chars().count() > MAX_WINDOW_QUERY_CHARS {
                return Err(format!(
                    "window query must not exceed {MAX_WINDOW_QUERY_CHARS} characters"
                ));
            }
            if q.chars().any(|c| c.is_control()) {
                return Err("window query must not contain control characters".to_string());
            }
        }

        match self.action {
            WindowActionKind::MinimizeAll => Ok(WindowAction::MinimizeAll),
            WindowActionKind::RestoreAll => Ok(WindowAction::RestoreAll),
            WindowActionKind::List => Ok(WindowAction::List),
            WindowActionKind::Focus => Ok(WindowAction::Focus {
                query: require_query(self.action, query)?,
            }),
            WindowActionKind::Minimize => Ok(WindowAction::Minimize {
                query: require_query(self.action, query)?,
            }),
            WindowActionKind::Maximize => Ok(WindowAction::Maximize {
                query: require_query(self.action, query)?,
            }),
            WindowActionKind::Close => Ok(WindowAction::Close {
                query: require_query(self.action, query)?,
            }),
            WindowActionKind::Launch => {
                let raw_app = require_query(self.action, query)?;
                let sanitized = sanitize_launch_query(&raw_app)?;
                Ok(WindowAction::Launch { app: sanitized })
            }
            WindowActionKind::Screenshot => Ok(WindowAction::Screenshot {
                target: classify_screenshot_target(query),
            }),
        }
    }
}

fn require_query(action: WindowActionKind, query: Option<&str>) -> Result<String, String> {
    query
        .map(ToString::to_string)
        .ok_or_else(|| format!("window action '{action}' requires a non-empty query"))
}

/// Parse a `window_action` SSE JSON payload into a `WindowActionEvent`.
pub fn parse_window_action_event(raw_json: &str) -> Result<WindowActionEvent, serde_json::Error> {
    serde_json::from_str(raw_json)
}

/// Snapshot of a single user-visible desktop window returned by `list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopWindowInfo {
    pub id: String,
    pub title: String,
    pub app: String,
    pub active: bool,
    pub minimized: bool,
    pub maximized: bool,
}

/// Result payload posted back to `POST /api/v1/voice/desktop/window/result`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowActionResult {
    pub id: String,
    pub ok: bool,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<Vec<DesktopWindowInfo>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot_base64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot_mime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot_filename: Option<String>,
}

impl WindowActionResult {
    pub fn ok(id: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ok: true,
            message: message.into(),
            windows: None,
            attachment_id: None,
            screenshot_base64: None,
            screenshot_mime: None,
            screenshot_filename: None,
        }
    }

    pub fn ok_with_windows(
        id: impl Into<String>,
        message: impl Into<String>,
        windows: Vec<DesktopWindowInfo>,
    ) -> Self {
        Self {
            id: id.into(),
            ok: true,
            message: message.into(),
            windows: Some(windows),
            attachment_id: None,
            screenshot_base64: None,
            screenshot_mime: None,
            screenshot_filename: None,
        }
    }

    pub fn ok_with_screenshot(
        id: impl Into<String>,
        message: impl Into<String>,
        screenshot_base64: impl Into<String>,
        screenshot_mime: impl Into<String>,
        screenshot_filename: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            ok: true,
            message: message.into(),
            windows: None,
            attachment_id: None,
            screenshot_base64: Some(screenshot_base64.into()),
            screenshot_mime: Some(screenshot_mime.into()),
            screenshot_filename: Some(screenshot_filename.into()),
        }
    }

    pub fn err(id: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ok: false,
            message: message.into(),
            windows: None,
            attachment_id: None,
            screenshot_base64: None,
            screenshot_mime: None,
            screenshot_filename: None,
        }
    }
}

/// Returns `true` when the given window metadata belongs to VoxLoop itself.
pub fn is_voxloop_window(title: &str, app: &str) -> bool {
    let title_lc = title.to_ascii_lowercase();
    let app_lc = app.to_ascii_lowercase();
    app_lc.contains("voxloop") || title_lc.contains("voxloop")
}

/// Returns `true` when the caller explicitly named `"voxloop"` in their query.
pub fn query_explicitly_targets_voxloop(query: &str) -> bool {
    query.trim().to_ascii_lowercase().contains("voxloop")
}

fn normalize_app_token(app: &str) -> String {
    let trimmed = app.trim().to_ascii_lowercase();
    trimmed
        .strip_suffix(".desktop")
        .unwrap_or(&trimmed)
        .to_string()
}

fn app_short_name(normalized_app: &str) -> &str {
    normalized_app
        .rsplit('.')
        .next()
        .filter(|seg| !seg.is_empty())
        .unwrap_or(normalized_app)
}

fn looks_like_uuid(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    bytes.iter().enumerate().all(|(idx, &b)| {
        if matches!(idx, 8 | 13 | 18 | 23) {
            b == b'-'
        } else {
            b.is_ascii_hexdigit()
        }
    })
}

fn strip_optional_braces(s: &str) -> &str {
    s.strip_prefix('{')
        .and_then(|inner| inner.strip_suffix('}'))
        .unwrap_or(s)
}

fn window_id_matches(window_id: &str, query_lc: &str) -> bool {
    let id_lc = window_id.trim().to_ascii_lowercase();
    if id_lc.is_empty() || query_lc.is_empty() {
        return false;
    }
    if id_lc == query_lc {
        return true;
    }

    let id_unbraced = strip_optional_braces(&id_lc);
    let q_unbraced = strip_optional_braces(query_lc);
    if looks_like_uuid(id_unbraced) && id_unbraced == q_unbraced {
        return true;
    }

    if let (Some(id_hex), Some(q_hex)) = (
        normalize_x11_window_id(&id_lc),
        normalize_x11_window_id(query_lc),
    ) && id_hex == q_hex
    {
        return true;
    }

    false
}

fn match_tier(window: &DesktopWindowInfo, query_lc: &str) -> Option<u8> {
    if window_id_matches(&window.id, query_lc) {
        return Some(0);
    }

    let app_norm = normalize_app_token(&window.app);
    let short_app = app_short_name(&app_norm);
    let title_lc = window.title.trim().to_ascii_lowercase();

    if !app_norm.is_empty() && (app_norm == query_lc || short_app == query_lc) {
        return Some(1);
    }
    if !app_norm.is_empty() && (app_norm.starts_with(query_lc) || short_app.starts_with(query_lc)) {
        return Some(2);
    }
    if !app_norm.is_empty() && app_norm.contains(query_lc) {
        return Some(3);
    }
    if !title_lc.is_empty() && title_lc == query_lc {
        return Some(4);
    }
    if !title_lc.is_empty() && title_lc.contains(query_lc) {
        return Some(5);
    }
    None
}

/// Find all windows matching `query` (case-insensitive substring match on `app` / `title`),
/// ranked from best match to weakest match.
///
/// When `protect_voxloop` is `true`, VoxLoop's own windows are excluded unless `query`
/// explicitly mentions `"voxloop"`.
pub fn match_windows<'a>(
    windows: &'a [DesktopWindowInfo],
    query: &str,
    protect_voxloop: bool,
) -> Vec<&'a DesktopWindowInfo> {
    let query_lc = query.trim().to_ascii_lowercase();
    if query_lc.is_empty() {
        return Vec::new();
    }
    let allow_voxloop = !protect_voxloop || query_explicitly_targets_voxloop(&query_lc);

    let mut ranked: Vec<(u8, bool, bool, usize, usize, &'a DesktopWindowInfo)> = windows
        .iter()
        .enumerate()
        .filter(|(_, w)| allow_voxloop || !is_voxloop_window(&w.title, &w.app))
        .filter_map(|(idx, w)| {
            let tier = match_tier(w, &query_lc)?;
            // Lower tuple sorts earlier: lower tier, active first, non-minimized first, shorter title, original index.
            Some((tier, !w.active, w.minimized, w.title.len(), idx, w))
        })
        .collect();

    ranked.sort_by_key(|&(tier, not_active, minimized, title_len, idx, _)| {
        (tier, not_active, minimized, title_len, idx)
    });

    ranked.into_iter().map(|(_, _, _, _, _, w)| w).collect()
}

/// Select the single best-matching window for `query`.
pub fn select_best_window<'a>(
    windows: &'a [DesktopWindowInfo],
    query: &str,
    protect_voxloop: bool,
) -> Option<&'a DesktopWindowInfo> {
    match_windows(windows, query, protect_voxloop)
        .into_iter()
        .next()
}

/// Select the target window for a graceful `Close` action, refusing to close VoxLoop itself
/// unless the query explicitly names `"voxloop"`.
pub fn select_close_target<'a>(
    windows: &'a [DesktopWindowInfo],
    query: &str,
) -> Result<&'a DesktopWindowInfo, String> {
    if let Some(target) = select_best_window(windows, query, true) {
        return Ok(target);
    }
    if select_best_window(windows, query, false).is_some() {
        return Err(
            "Refusing to close VoxLoop unless the query explicitly names 'voxloop'".to_string(),
        );
    }
    Err(format!("No open window matching '{}'", query.trim()))
}

/// Escape an arbitrary Rust string for safe inclusion inside a double-quoted JavaScript string
/// literal (`"..."`), neutralizing quotes, backslashes, line separators, and control chars.
pub fn escape_js_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\'' => out.push_str("\\'"),
            '`' => out.push_str("\\`"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 || c == '\u{007f}' => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

fn js_literal(input: &str) -> String {
    format!("\"{}\"", escape_js_string(input))
}

/// D-Bus callback parameters embedded into transient KWin scripts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KwinCallbackTarget<'a> {
    pub bus_name: &'a str,
    pub object_path: &'a str,
    pub interface: &'a str,
    pub method: &'a str,
    pub token: &'a str,
}

/// Concrete KDE Plasma 6 KWin scripting operation to render into JavaScript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KwinScriptOperation {
    List,
    MinimizeAll,
    RestoreAll,
    FocusById(String),
    FocusAndReportPrevious {
        id: String,
    },
    GetActiveWindowId,
    RestoreState {
        prev_active_id: Option<String>,
        prev_desktop_id: Option<String>,
        re_minimize_id: Option<String>,
    },
    MinimizeByIds(Vec<String>),
    MaximizeToggleById(String),
    CloseById(String),
}

/// Focus/desktop state snapshot returned by KWin scripts during focus-and-restore operations.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KwinFocusState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev_active_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev_desktop_id: Option<String>,
    #[serde(default)]
    pub target_was_minimized: bool,
}

/// Parsed JSON payload delivered back from a KWin script via `callDBus(...)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KwinCallbackPayload {
    pub ok: bool,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<Vec<DesktopWindowInfo>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_state: Option<KwinFocusState>,
}

/// Parse the JSON payload string passed by a KWin script to our `callDBus` callback method.
pub fn parse_kwin_callback_payload(raw_json: &str) -> Result<KwinCallbackPayload, String> {
    serde_json::from_str(raw_json).map_err(|e| format!("invalid KWin callback JSON: {e}"))
}

/// Generate a KDE Plasma 6 KWin JavaScript snippet (`workspace.windowList()`,
/// `workspace.activeWindow`, `w.normalWindow`, `w.skipTaskbar`, `w.setMaximize`,
/// `w.closeWindow`, `callDBus`) for the requested operation.
pub fn build_kwin_script(op: &KwinScriptOperation, cb: &KwinCallbackTarget<'_>) -> String {
    let preamble = r#"(function () {
    function isUserWindow(w) {
        if (!w || !w.normalWindow || w.skipTaskbar) return false;
        if (w.desktopWindow || w.dock || w.splash || w.notification || w.onScreenDisplay || w.specialWindow) return false;
        return true;
    }
    function isMaximized(w) {
        if (typeof w.maximizeMode === "number") {
            return w.maximizeMode === 3;
        }
        try {
            var area = workspace.clientArea(KWin.MaximizeArea, w);
            return w.width >= area.width - 4 && w.height >= area.height - 4;
        } catch (_) {
            return false;
        }
    }
    function windowApp(w) {
        var rc = String(w.resourceClass || "").trim();
        if (rc.length > 0) return rc;
        return String(w.desktopFileName || "").trim();
    }
    function snapshotWindow(w) {
        return {
            id: String(w.internalId),
            title: String(w.caption || ""),
            app: windowApp(w),
            active: Boolean(w.active),
            minimized: Boolean(w.minimized),
            maximized: isMaximized(w)
        };
    }
    function findById(targetId) {
        var list = workspace.windowList();
        for (var i = 0; i < list.length; i++) {
            if (String(list[i].internalId) === targetId) return list[i];
        }
        return null;
    }
    function currentDesktopId() {
        try {
            var d = workspace.currentDesktop;
            if (d && d.id !== undefined && d.id !== null) return String(d.id);
        } catch (_) {}
        return null;
    }
    function findDesktopById(desktopId) {
        if (!desktopId) return null;
        try {
            var desktops = workspace.desktops;
            if (desktops) {
                for (var i = 0; i < desktops.length; i++) {
                    if (String(desktops[i].id) === desktopId) return desktops[i];
                }
            }
        } catch (_) {}
        return null;
    }
    function activeWindowId() {
        try {
            var aw = workspace.activeWindow;
            if (aw && aw.internalId !== undefined && aw.internalId !== null) {
                return String(aw.internalId);
            }
        } catch (_) {}
        return null;
    }
    function activateWindow(w) {
        if (w.minimized) {
            w.minimized = false;
        }
        try {
            if (w.desktops && w.desktops.length > 0 && !w.onAllDesktops && w.desktops.indexOf(workspace.currentDesktop) === -1) {
                workspace.currentDesktop = w.desktops[0];
            }
        } catch (_) {}
        workspace.activeWindow = w;
    }
    var result = { ok: false, message: "No action executed" };
    try {
"#;

    let body = match op {
        KwinScriptOperation::List => r#"        var list = workspace.windowList();
        var windows = [];
        for (var i = 0; i < list.length; i++) {
            var w = list[i];
            if (isUserWindow(w)) {
                windows.push(snapshotWindow(w));
            }
        }
        result = { ok: true, message: "Listed " + windows.length + " window(s)", windows: windows };
"#
        .to_string(),
        KwinScriptOperation::MinimizeAll => r#"        var list = workspace.windowList();
        var count = 0;
        for (var i = 0; i < list.length; i++) {
            var w = list[i];
            if (isUserWindow(w) && !w.minimized && w.minimizable !== false) {
                w.minimized = true;
                count++;
            }
        }
        result = {
            ok: true,
            message: count > 0 ? ("Minimized " + count + " window(s)") : "All windows are already minimized"
        };
"#
        .to_string(),
        KwinScriptOperation::RestoreAll => r#"        if (workspace.showingDesktop) {
            workspace.showingDesktop = false;
        }
        var list = workspace.windowList();
        var count = 0;
        for (var i = 0; i < list.length; i++) {
            var w = list[i];
            if (isUserWindow(w) && w.minimized) {
                w.minimized = false;
                count++;
            }
        }
        result = {
            ok: true,
            message: count > 0 ? ("Restored " + count + " window(s)") : "No minimized windows to restore"
        };
"#
        .to_string(),
        KwinScriptOperation::FocusById(id) => {
            let lit = js_literal(id);
            format!(
                r#"        var w = findById({lit});
        if (!w) {{
            result = {{ ok: false, message: "Target window is no longer open" }};
        }} else {{
            activateWindow(w);
            result = {{ ok: true, message: "Focused " + (String(w.caption || "").trim() || windowApp(w) || "window") }};
        }}
"#
            )
        }
        KwinScriptOperation::FocusAndReportPrevious { id } => {
            let lit = js_literal(id);
            format!(
                r#"        var prevActiveId = activeWindowId();
        var prevDesktopId = currentDesktopId();
        var w = findById({lit});
        if (!w) {{
            result = {{ ok: false, message: "Target window is no longer open" }};
        }} else {{
            var targetWasMinimized = Boolean(w.minimized);
            activateWindow(w);
            var focusState = {{
                active_id: activeWindowId(),
                prev_active_id: prevActiveId,
                prev_desktop_id: prevDesktopId,
                target_was_minimized: targetWasMinimized
            }};
            result = {{
                ok: true,
                message: "Focused " + (String(w.caption || "").trim() || windowApp(w) || "window"),
                focus_state: focusState
            }};
        }}
"#
            )
        }
        KwinScriptOperation::GetActiveWindowId => r#"        var curActiveId = activeWindowId();
        result = {
            ok: true,
            message: curActiveId ? ("Active window " + curActiveId) : "No active window",
            focus_state: {
                active_id: curActiveId,
                prev_active_id: null,
                prev_desktop_id: currentDesktopId(),
                target_was_minimized: false
            }
        };
"#
        .to_string(),
        KwinScriptOperation::RestoreState {
            prev_active_id,
            prev_desktop_id,
            re_minimize_id,
        } => {
            let prev_active_js = prev_active_id
                .as_deref()
                .map(js_literal)
                .unwrap_or_else(|| "null".to_string());
            let prev_desktop_js = prev_desktop_id
                .as_deref()
                .map(js_literal)
                .unwrap_or_else(|| "null".to_string());
            let re_minimize_js = re_minimize_id
                .as_deref()
                .map(js_literal)
                .unwrap_or_else(|| "null".to_string());
            format!(
                r#"        var reMinimizeId = {re_minimize_js};
        var prevDesktopId = {prev_desktop_js};
        var prevActiveId = {prev_active_js};
        if (reMinimizeId) {{
            var rm = findById(reMinimizeId);
            if (rm && !rm.minimized && rm.minimizable !== false) {{
                rm.minimized = true;
            }}
        }}
        if (prevDesktopId) {{
            var desk = findDesktopById(prevDesktopId);
            if (desk) {{
                try {{
                    workspace.currentDesktop = desk;
                }} catch (_) {{}}
            }}
        }}
        if (prevActiveId && prevActiveId !== reMinimizeId) {{
            var prev = findById(prevActiveId);
            if (prev) {{
                activateWindow(prev);
            }}
        }}
        result = {{ ok: true, message: "Restored previous window state" }};
"#
            )
        }
        KwinScriptOperation::MinimizeByIds(ids) => {
            let array_items: Vec<String> = ids.iter().map(|id| js_literal(id)).collect();
            let array_js = format!("[{}]", array_items.join(", "));
            format!(
                r#"        var targetIds = {array_js};
        var count = 0;
        var already = 0;
        var lastTitle = "";
        for (var i = 0; i < targetIds.length; i++) {{
            var w = findById(targetIds[i]);
            if (!w) continue;
            lastTitle = String(w.caption || "").trim() || windowApp(w);
            if (w.minimized) {{
                already++;
            }} else if (w.minimizable !== false) {{
                w.minimized = true;
                count++;
            }}
        }}
        if (count > 0) {{
            result = {{
                ok: true,
                message: count === 1 && lastTitle ? ("Minimized " + lastTitle) : ("Minimized " + count + " window(s)")
            }};
        }} else if (already > 0) {{
            result = {{ ok: true, message: "Matching window(s) already minimized" }};
        }} else {{
            result = {{ ok: false, message: "Target window is no longer open" }};
        }}
"#
            )
        }
        KwinScriptOperation::MaximizeToggleById(id) => {
            let lit = js_literal(id);
            format!(
                r#"        var w = findById({lit});
        if (!w) {{
            result = {{ ok: false, message: "Target window is no longer open" }};
        }} else {{
            var label = String(w.caption || "").trim() || windowApp(w) || "window";
            var wasMinimized = Boolean(w.minimized);
            var wasMaximized = isMaximized(w);
            if (wasMinimized) {{
                w.minimized = false;
            }}
            if (!wasMinimized && wasMaximized) {{
                w.setMaximize(false, false);
                workspace.activeWindow = w;
                result = {{ ok: true, message: "Restored " + label }};
            }} else {{
                w.setMaximize(true, true);
                activateWindow(w);
                result = {{ ok: true, message: "Maximized " + label }};
            }}
        }}
"#
            )
        }
        KwinScriptOperation::CloseById(id) => {
            let lit = js_literal(id);
            format!(
                r#"        var w = findById({lit});
        if (!w) {{
            result = {{ ok: false, message: "Target window is no longer open" }};
        }} else {{
            var label = String(w.caption || "").trim() || windowApp(w) || "window";
            w.closeWindow();
            result = {{ ok: true, message: "Closed " + label }};
        }}
"#
            )
        }
    };

    let epilogue = format!(
        r#"    }} catch (err) {{
        result = {{ ok: false, message: "KWin script error: " + String(err) }};
    }}
    callDBus({bus}, {path}, {iface}, {method}, {token}, JSON.stringify(result));
}})();
"#,
        bus = js_literal(cb.bus_name),
        path = js_literal(cb.object_path),
        iface = js_literal(cb.interface),
        method = js_literal(cb.method),
        token = js_literal(cb.token),
    );

    format!("{preamble}{body}{epilogue}")
}

/// Normalize an X11 window ID (e.g. `"0x04a00007"` or `"0x4A00007"`) to canonical lowercase
/// `"0x4a00007"` form so `wmctrl` and `xprop` outputs compare reliably.
pub fn normalize_x11_window_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))?;
    let val = u64::from_str_radix(hex, 16).ok()?;
    if val == 0 {
        return None;
    }
    Some(format!("0x{val:x}"))
}

/// Parsed `_NET_WM_STATE` flags for an X11 window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct X11WindowState {
    pub minimized: bool,
    pub maximized: bool,
    pub skip_taskbar: bool,
}

/// Parse `xprop -id <id> _NET_WM_STATE` stdout into `X11WindowState`.
pub fn parse_xprop_wm_state(stdout: &str) -> X11WindowState {
    let minimized = stdout.contains("_NET_WM_STATE_HIDDEN");
    let max_v = stdout.contains("_NET_WM_STATE_MAXIMIZED_VERT");
    let max_h = stdout.contains("_NET_WM_STATE_MAXIMIZED_HORZ");
    let skip_taskbar = stdout.contains("_NET_WM_STATE_SKIP_TASKBAR");
    X11WindowState {
        minimized,
        maximized: max_v && max_h,
        skip_taskbar,
    }
}

/// Parse `xprop -root _NET_ACTIVE_WINDOW` output into a normalized X11 window ID.
pub fn parse_xprop_active_window(stdout: &str) -> Option<String> {
    let token = stdout
        .split('#')
        .nth(1)?
        .split(|c: char| c.is_whitespace() || c == ',')
        .find(|s| !s.is_empty())?;
    normalize_x11_window_id(token)
}

fn is_x11_desktop_shell_class(app: &str) -> bool {
    let lc = app.to_ascii_lowercase();
    matches!(
        lc.as_str(),
        "plasmashell"
            | "kdesktop"
            | "xfce4-panel"
            | "xfdesktop"
            | "gnome-shell"
            | "plank"
            | "polybar"
            | "docky"
            | "tint2"
            | "latte-dock"
    )
}

/// Parse `wmctrl -lx` stdout into a filtered list of user windows.
pub fn parse_wmctrl_lx_output(
    stdout: &str,
    active_window_id: Option<&str>,
    states_by_id: &HashMap<String, X11WindowState>,
) -> Vec<DesktopWindowInfo> {
    let active_norm = active_window_id.and_then(normalize_x11_window_id);
    let mut windows = Vec::new();

    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Format: <wid> <desktop> <wm_class> <host> <title...>
        let mut parts = trimmed.split_whitespace();
        let Some(raw_id) = parts.next() else {
            continue;
        };
        let Some(norm_id) = normalize_x11_window_id(raw_id) else {
            continue;
        };
        let Some(desktop_str) = parts.next() else {
            continue;
        };
        let desktop_num = desktop_str.parse::<i32>().unwrap_or(0);
        let Some(wm_class) = parts.next() else {
            continue;
        };
        let Some(host) = parts.next() else {
            continue;
        };

        // Reconstruct title preserving original internal spaces by finding `host` after `wm_class`.
        let title = extract_wmctrl_title(trimmed, raw_id, desktop_str, wm_class, host);
        let app = wm_class
            .split('.')
            .next_back()
            .filter(|s| !s.is_empty())
            .unwrap_or(wm_class)
            .to_string();

        let state = states_by_id.get(&norm_id).copied().unwrap_or_default();
        if state.skip_taskbar {
            continue;
        }
        if desktop_num < 0 && is_x11_desktop_shell_class(&app) {
            continue;
        }
        if is_x11_desktop_shell_class(&app) && title.to_ascii_lowercase().starts_with("desktop") {
            continue;
        }

        let active = active_norm.as_deref() == Some(norm_id.as_str());
        windows.push(DesktopWindowInfo {
            id: norm_id,
            title,
            app,
            active,
            minimized: state.minimized,
            maximized: state.maximized,
        });
    }

    windows
}

fn extract_wmctrl_title(
    line: &str,
    raw_id: &str,
    desktop: &str,
    wm_class: &str,
    host: &str,
) -> String {
    let mut rest = line;
    for token in [raw_id, desktop, wm_class, host] {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix(token) {
            rest = after;
        } else {
            return String::new();
        }
    }
    rest.trim().to_string()
}

/// Sanitize and validate an application launch query so shell metacharacters, flag injection,
/// path traversal, and control characters are strictly rejected.
pub fn sanitize_launch_query(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("application name must not be empty".to_string());
    }
    if trimmed.chars().count() > MAX_LAUNCH_APP_CHARS {
        return Err(format!(
            "application name must not exceed {MAX_LAUNCH_APP_CHARS} characters"
        ));
    }
    if trimmed.starts_with('-') || trimmed.starts_with('.') {
        return Err("application name must not start with '-' or '.'".to_string());
    }
    if trimmed.contains("..") {
        return Err("application name must not contain path traversal ('..')".to_string());
    }

    for ch in trimmed.chars() {
        let allowed = ch.is_ascii_alphanumeric()
            || matches!(ch, ' ' | '.' | '_' | '+' | '-');
        if !allowed {
            return Err(format!(
                "application name contains disallowed character '{ch}'"
            ));
        }
    }

    // Collapse repeated spaces cleanly.
    let collapsed = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return Err("application name must not be empty".to_string());
    }
    Ok(collapsed)
}

/// Metadata parsed from the `[Desktop Entry]` section of an XDG `.desktop` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopEntryMeta {
    pub desktop_id: String,
    pub path: PathBuf,
    pub name: String,
    pub no_display: bool,
    pub hidden: bool,
    pub is_application: bool,
}

/// Parse an XDG `.desktop` file's `[Desktop Entry]` section.
pub fn parse_desktop_entry(
    desktop_id: &str,
    path: PathBuf,
    content: &str,
) -> Option<DesktopEntryMeta> {
    let mut in_main_section = false;
    let mut name = String::new();
    let mut no_display = false;
    let mut hidden = false;
    let mut is_application = false;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_main_section = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_main_section {
            continue;
        }
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        match key {
            "Type" => {
                is_application = val.eq_ignore_ascii_case("Application");
            }
            "Name" => {
                if name.is_empty() {
                    name = val.to_string();
                }
            }
            "NoDisplay" => {
                no_display = val.eq_ignore_ascii_case("true");
            }
            "Hidden" => {
                hidden = val.eq_ignore_ascii_case("true");
            }
            _ => {}
        }
    }

    if !is_application {
        return None;
    }

    Some(DesktopEntryMeta {
        desktop_id: desktop_id.to_string(),
        path,
        name,
        no_display,
        hidden,
        is_application,
    })
}

/// Match a sanitized launch query against discovered `.desktop` application entries.
pub fn match_desktop_entry<'a>(
    entries: &'a [DesktopEntryMeta],
    query: &str,
) -> Option<&'a DesktopEntryMeta> {
    let q_lc = query.trim().to_ascii_lowercase();
    let q_no_ext = q_lc.strip_suffix(".desktop").unwrap_or(&q_lc);
    if q_no_ext.is_empty() {
        return None;
    }

    let mut best: Option<(u8, usize, &'a DesktopEntryMeta)> = None;
    for entry in entries {
        if !entry.is_application || entry.no_display || entry.hidden {
            continue;
        }
        let id_lc = entry.desktop_id.to_ascii_lowercase();
        let id_stem = id_lc.strip_suffix(".desktop").unwrap_or(&id_lc);
        let id_short = app_short_name(id_stem);
        let name_lc = entry.name.to_ascii_lowercase();

        let tier = if id_lc == q_lc || id_stem == q_no_ext {
            Some(0)
        } else if id_short == q_no_ext {
            Some(1)
        } else if !name_lc.is_empty() && name_lc == q_no_ext {
            Some(2)
        } else if id_stem.starts_with(q_no_ext) || id_short.starts_with(q_no_ext) {
            Some(3)
        } else if !name_lc.is_empty() && name_lc.starts_with(q_no_ext) {
            Some(4)
        } else if id_stem.contains(q_no_ext) || (!name_lc.is_empty() && name_lc.contains(q_no_ext))
        {
            Some(5)
        } else {
            None
        };

        if let Some(tier) = tier {
            let candidate = (tier, id_stem.len(), entry);
            if best.is_none_or(|b| (candidate.0, candidate.1) < (b.0, b.1)) {
                best = Some(candidate);
            }
        }
    }

    best.map(|(_, _, entry)| entry)
}

/// Match a single-token query against `ALLOWLISTED_LAUNCH_COMMANDS`.
pub fn match_allowlisted_command(query: &str) -> Option<&'static str> {
    let trimmed = query.trim();
    if trimmed.contains(' ') {
        return None;
    }
    let q_lc = trimmed.to_ascii_lowercase();
    let q_stem = q_lc.strip_suffix(".desktop").unwrap_or(&q_lc);
    ALLOWLISTED_LAUNCH_COMMANDS
        .iter()
        .copied()
        .find(|&cmd| cmd == q_stem)
}

/// Resolved, shell-free plan for launching an application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchPlan {
    DesktopEntry {
        desktop_id: String,
        path: PathBuf,
        display_name: String,
    },
    AllowlistedBinary {
        command: &'static str,
    },
}

/// Validate `query` and resolve it into a safe `LaunchPlan` (preferring an installed `.desktop`
/// application entry, falling back to `ALLOWLISTED_LAUNCH_COMMANDS`).
pub fn resolve_launch_plan(
    query: &str,
    desktop_entries: &[DesktopEntryMeta],
) -> Result<LaunchPlan, String> {
    let sanitized = sanitize_launch_query(query)?;
    if let Some(entry) = match_desktop_entry(desktop_entries, &sanitized) {
        let display_name = if entry.name.trim().is_empty() {
            entry.desktop_id.clone()
        } else {
            entry.name.clone()
        };
        return Ok(LaunchPlan::DesktopEntry {
            desktop_id: entry.desktop_id.clone(),
            path: entry.path.clone(),
            display_name,
        });
    }
    if let Some(command) = match_allowlisted_command(&sanitized) {
        return Ok(LaunchPlan::AllowlistedBinary { command });
    }
    Err(format!(
        "No installed desktop application or allowlisted command matched '{sanitized}'"
    ))
}

/// Scan standard XDG desktop application directories on Linux for `.desktop` entries.
pub fn scan_xdg_desktop_entries() -> Vec<DesktopEntryMeta> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(xdg_data_home) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(xdg_data_home).join("applications"));
    } else if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(&home).join(".local/share/applications"));
        dirs.push(PathBuf::from(&home).join(".local/share/flatpak/exports/share/applications"));
    }
    dirs.push(PathBuf::from("/usr/local/share/applications"));
    dirs.push(PathBuf::from("/usr/share/applications"));
    dirs.push(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
    dirs.push(PathBuf::from("/var/lib/snapd/desktop/applications"));

    let mut entries = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();
    for dir in dirs {
        scan_desktop_dir(&dir, &mut seen_ids, &mut entries);
    }
    entries
}

fn scan_desktop_dir(
    dir: &Path,
    seen_ids: &mut std::collections::HashSet<String>,
    out: &mut Vec<DesktopEntryMeta>,
) {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let desktop_id = file_name.to_string();
        if !seen_ids.insert(desktop_id.to_ascii_lowercase()) {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Some(meta) = parse_desktop_entry(&desktop_id, path, &content) {
            out.push(meta);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_windows() -> Vec<DesktopWindowInfo> {
        vec![
            DesktopWindowInfo {
                id: "{1}".to_string(),
                title: "VoxLoop".to_string(),
                app: "voxloop-desktop".to_string(),
                active: false,
                minimized: false,
                maximized: false,
            },
            DesktopWindowInfo {
                id: "{2}".to_string(),
                title: "Rust Docs — Mozilla Firefox".to_string(),
                app: "firefox".to_string(),
                active: false,
                minimized: true,
                maximized: false,
            },
            DesktopWindowInfo {
                id: "{3}".to_string(),
                title: "GitHub — Mozilla Firefox".to_string(),
                app: "firefox".to_string(),
                active: true,
                minimized: false,
                maximized: true,
            },
            DesktopWindowInfo {
                id: "{4}".to_string(),
                title: "~ : bash — Konsole".to_string(),
                app: "org.kde.konsole".to_string(),
                active: false,
                minimized: false,
                maximized: false,
            },
            DesktopWindowInfo {
                id: "{5}".to_string(),
                title: "notes.md — Visual Studio Code".to_string(),
                app: "code".to_string(),
                active: false,
                minimized: false,
                maximized: false,
            },
        ]
    }

    #[test]
    fn parses_window_action_events_for_all_eight_actions() {
        let cases = [
            (
                r#"{"id":"wact-1","action":"minimize_all","target_device":"linux-desk","created_at":"2026-01-01T00:00:00Z"}"#,
                WindowAction::MinimizeAll,
            ),
            (
                r#"{"id":"wact-2","action":"restore_all","target_device":"linux-desk","created_at":"2026-01-01T00:00:00Z"}"#,
                WindowAction::RestoreAll,
            ),
            (
                r#"{"id":"wact-3","action":"focus","target_device":"linux-desk","query":"firefox","from_peer":"agent-1","created_at":"2026-01-01T00:00:00Z"}"#,
                WindowAction::Focus {
                    query: "firefox".to_string(),
                },
            ),
            (
                r#"{"id":"wact-4","action":"minimize","target_device":"linux-desk","query":"konsole","created_at":"2026-01-01T00:00:00Z"}"#,
                WindowAction::Minimize {
                    query: "konsole".to_string(),
                },
            ),
            (
                r#"{"id":"wact-5","action":"maximize","target_device":"linux-desk","query":"code","created_at":"2026-01-01T00:00:00Z"}"#,
                WindowAction::Maximize {
                    query: "code".to_string(),
                },
            ),
            (
                r#"{"id":"wact-6","action":"close","target_device":"linux-desk","query":"notes.md","created_at":"2026-01-01T00:00:00Z"}"#,
                WindowAction::Close {
                    query: "notes.md".to_string(),
                },
            ),
            (
                r#"{"id":"wact-7","action":"list","target_device":"linux-desk","created_at":"2026-01-01T00:00:00Z"}"#,
                WindowAction::List,
            ),
            (
                r#"{"id":"wact-8","action":"launch","target_device":"linux-desk","query":"firefox","created_at":"2026-01-01T00:00:00Z"}"#,
                WindowAction::Launch {
                    app: "firefox".to_string(),
                },
            ),
            (
                r#"{"id":"wact-8b","action":"screenshot","target_device":"linux-desk","created_at":"2026-01-01T00:00:00Z"}"#,
                WindowAction::Screenshot {
                    target: WindowScreenshotTarget::CurrentMonitor,
                },
            ),
            (
                r#"{"id":"wact-8c","action":"screenshot","target_device":"linux-desk","query":"full","created_at":"2026-01-01T00:00:00Z"}"#,
                WindowAction::Screenshot {
                    target: WindowScreenshotTarget::FullDesktop,
                },
            ),
            (
                r#"{"id":"wact-8d","action":"screenshot","target_device":"linux-desk","query":"active","created_at":"2026-01-01T00:00:00Z"}"#,
                WindowAction::Screenshot {
                    target: WindowScreenshotTarget::ActiveWindow,
                },
            ),
            (
                r#"{"id":"wact-8e","action":"screenshot","target_device":"linux-desk","query":"firefox","created_at":"2026-01-01T00:00:00Z"}"#,
                WindowAction::Screenshot {
                    target: WindowScreenshotTarget::Window {
                        query: "firefox".to_string(),
                    },
                },
            ),
        ];

        for (raw, expected) in cases {
            let ev = parse_window_action_event(raw).expect("valid window_action JSON");
            let parsed = ev.into_action().expect("valid WindowAction");
            assert_eq!(parsed, expected);
        }

        // Missing required query fails validation.
        let missing_query = parse_window_action_event(
            r#"{"id":"wact-9","action":"focus","target_device":"linux-desk","created_at":"2026-01-01T00:00:00Z"}"#,
        )
        .unwrap();
        assert!(missing_query.into_action().is_err());

        // Control characters in query fail validation (including screenshot).
        let ctrl_query = parse_window_action_event(
            r#"{"id":"wact-10","action":"focus","target_device":"linux-desk","query":"fire\nfox","created_at":"2026-01-01T00:00:00Z"}"#,
        )
        .unwrap();
        assert!(ctrl_query.into_action().is_err());

        let ctrl_shot = parse_window_action_event(
            r#"{"id":"wact-11","action":"screenshot","target_device":"linux-desk","query":"fire\u0000fox","created_at":"2026-01-01T00:00:00Z"}"#,
        )
        .unwrap();
        assert!(ctrl_shot.into_action().is_err());
    }

    #[test]
    fn classifies_screenshot_targets_for_monitor_full_active_and_window_queries() {
        assert_eq!(
            WindowActionKind::from_str("screenshot").unwrap(),
            WindowActionKind::Screenshot
        );
        assert_eq!(WindowActionKind::Screenshot.as_str(), "screenshot");
        assert!(!WindowActionKind::Screenshot.requires_query());

        for q in [None, Some(""), Some("   "), Some("monitor"), Some("SCREEN"), Some("  monitor  ")] {
            assert_eq!(
                classify_screenshot_target(q),
                WindowScreenshotTarget::CurrentMonitor,
                "expected CurrentMonitor for {q:?}"
            );
        }

        for q in [Some("full"), Some("ALL"), Some("desktop"), Some(" Full ")] {
            assert_eq!(
                classify_screenshot_target(q),
                WindowScreenshotTarget::FullDesktop,
                "expected FullDesktop for {q:?}"
            );
        }

        for q in [Some("active"), Some("CURRENT"), Some(" Active ")] {
            assert_eq!(
                classify_screenshot_target(q),
                WindowScreenshotTarget::ActiveWindow,
                "expected ActiveWindow for {q:?}"
            );
        }

        assert_eq!(
            classify_screenshot_target(Some("  firefox  ")),
            WindowScreenshotTarget::Window {
                query: "firefox".to_string()
            }
        );
        assert_eq!(
            classify_screenshot_target(Some("Project Roadmap")),
            WindowScreenshotTarget::Window {
                query: "Project Roadmap".to_string()
            }
        );
        assert_eq!(
            classify_screenshot_target(Some("ghostty")),
            WindowScreenshotTarget::Window {
                query: "ghostty".to_string()
            }
        );
    }

    #[test]
    fn result_payload_serializes_with_optional_windows_and_screenshot_fields() {
        let simple = WindowActionResult::ok("wact-1", "Minimized 3 window(s)");
        let json = serde_json::to_string(&simple).unwrap();
        assert_eq!(
            json,
            r#"{"id":"wact-1","ok":true,"message":"Minimized 3 window(s)"}"#
        );
        assert!(!json.contains("windows"));
        assert!(!json.contains("attachment_id"));
        assert!(!json.contains("screenshot_base64"));
        assert!(!json.contains("screenshot_mime"));
        assert!(!json.contains("screenshot_filename"));

        let listed = WindowActionResult::ok_with_windows(
            "wact-2",
            "Listed 1 window(s)",
            vec![DesktopWindowInfo {
                id: "{4}".to_string(),
                title: "~ : bash — Konsole".to_string(),
                app: "konsole".to_string(),
                active: true,
                minimized: false,
                maximized: false,
            }],
        );
        let back: WindowActionResult =
            serde_json::from_str(&serde_json::to_string(&listed).unwrap()).unwrap();
        assert_eq!(back, listed);

        let shot = WindowActionResult::ok_with_screenshot(
            "wact-3",
            "Captured screenshot (active window, 1280x720)",
            "iVBORw0KGgo=",
            "image/png",
            "screenshot.png",
        );
        let shot_json = serde_json::to_string(&shot).unwrap();
        assert_eq!(
            shot_json,
            r#"{"id":"wact-3","ok":true,"message":"Captured screenshot (active window, 1280x720)","screenshot_base64":"iVBORw0KGgo=","screenshot_mime":"image/png","screenshot_filename":"screenshot.png"}"#
        );
        let shot_back: WindowActionResult = serde_json::from_str(&shot_json).unwrap();
        assert_eq!(shot_back, shot);

        let mut uploaded = WindowActionResult::ok("wact-4", "Captured screenshot (current monitor)");
        uploaded.attachment_id = Some("att-123".to_string());
        let uploaded_json = serde_json::to_string(&uploaded).unwrap();
        assert_eq!(
            uploaded_json,
            r#"{"id":"wact-4","ok":true,"message":"Captured screenshot (current monitor)","attachment_id":"att-123"}"#
        );
    }

    #[test]
    fn matches_windows_by_app_short_name_caption_and_activity_priority() {
        let wins = sample_windows();

        // Exact app match prefers active non-minimized Firefox over minimized Firefox.
        let best_ff = select_best_window(&wins, "FIREFOX", false).unwrap();
        assert_eq!(best_ff.id, "{3}");

        // Multiple Firefox windows returned in ranked order.
        let all_ff = match_windows(&wins, "firefox", false);
        assert_eq!(all_ff.len(), 2);
        assert_eq!(all_ff[0].id, "{3}");
        assert_eq!(all_ff[1].id, "{2}");

        // Reverse-DNS app class suffix matches "konsole".
        let best_konsole = select_best_window(&wins, "konsole", false).unwrap();
        assert_eq!(best_konsole.id, "{4}");

        // Caption substring match works when app doesn't match.
        let best_notes = select_best_window(&wins, "notes.md", false).unwrap();
        assert_eq!(best_notes.id, "{5}");
    }

    #[test]
    fn protects_voxloop_from_accidental_close_unless_explicitly_named() {
        let wins = sample_windows();

        // Generic substring like "desktop" or "loop" would match voxloop-desktop if unprotected,
        // but select_close_target refuses it!
        let err = select_close_target(&wins, "desktop").unwrap_err();
        assert!(err.contains("Refusing to close VoxLoop"), "got: {err}");

        let err2 = select_close_target(&wins, "loop").unwrap_err();
        assert!(err2.contains("Refusing to close VoxLoop"), "got: {err2}");

        // Explicitly naming "voxloop" allows closing it.
        let explicit = select_close_target(&wins, "voxloop").unwrap();
        assert_eq!(explicit.id, "{1}");

        // Closing another app still works normally.
        let ff = select_close_target(&wins, "firefox").unwrap();
        assert_eq!(ff.id, "{3}");
    }

    #[test]
    fn escapes_js_strings_and_builds_safe_plasma6_kwin_scripts() {
        let nasty = "foo\"; workspace.windowList().forEach(w => w.closeWindow()); //\n\r\t`'\\\u{2028}\u{2029}\x00";
        let escaped = escape_js_string(nasty);
        assert!(!escaped.contains('\n'));
        assert!(!escaped.contains('\r'));
        assert!(!escaped.contains('\x00'));
        assert!(!escaped.contains('\u{2028}'));
        assert!(!escaped.contains('\u{2029}'));
        assert!(escaped.contains("\\\""));
        assert!(escaped.contains("\\\\"));
        assert!(escaped.contains("\\`"));
        assert!(escaped.contains("\\'"));
        assert!(escaped.contains("\\u0000"));
        assert!(escaped.contains("\\u2028"));
        assert!(escaped.contains("\\u2029"));

        let cb = KwinCallbackTarget {
            bus_name: ":1.42",
            object_path: KWIN_CALLBACK_PATH,
            interface: KWIN_CALLBACK_INTERFACE,
            method: KWIN_CALLBACK_METHOD,
            token: "tok-123",
        };

        let list_js = build_kwin_script(&KwinScriptOperation::List, &cb);
        assert!(list_js.contains("workspace.windowList()"));
        assert!(!list_js.contains("clientList"));
        assert!(list_js.contains("w.normalWindow"));
        assert!(list_js.contains("w.skipTaskbar"));
        assert!(list_js.contains("callDBus(\":1.42\""));

        let min_all_js = build_kwin_script(&KwinScriptOperation::MinimizeAll, &cb);
        assert!(min_all_js.contains("w.minimized = true"));

        let restore_all_js = build_kwin_script(&KwinScriptOperation::RestoreAll, &cb);
        assert!(restore_all_js.contains("workspace.showingDesktop = false"));
        assert!(restore_all_js.contains("w.minimized = false"));

        let focus_js = build_kwin_script(&KwinScriptOperation::FocusById(nasty.to_string()), &cb);
        assert!(focus_js.contains("workspace.activeWindow = w"));
        assert!(focus_js.contains("findById(\"foo\\\";"));
        assert!(!focus_js.contains("findById(\"foo\";"));

        let max_js = build_kwin_script(
            &KwinScriptOperation::MaximizeToggleById("{3}".to_string()),
            &cb,
        );
        assert!(max_js.contains("w.setMaximize(true, true)"));
        assert!(max_js.contains("w.setMaximize(false, false)"));

        let close_js =
            build_kwin_script(&KwinScriptOperation::CloseById("{3}".to_string()), &cb);
        assert!(close_js.contains("w.closeWindow()"));
    }

    #[test]
    fn sanitizes_launch_queries_and_rejects_shell_injection() {
        for good in [
            "firefox",
            "org.kde.konsole",
            "org.kde.dolphin.desktop",
            "Visual Studio Code",
            "telegram-desktop",
            "c++",
        ] {
            assert!(
                sanitize_launch_query(good).is_ok(),
                "expected {good:?} to pass"
            );
        }

        for bad in [
            "",
            "   ",
            "-e bash",
            "--version",
            ".hidden",
            "../bin/sh",
            "/usr/bin/firefox",
            "firefox; rm -rf /",
            "firefox && id",
            "firefox | cat /etc/passwd",
            "$(whoami)",
            "`id`",
            "firefox > /tmp/x",
            "firefox\nid",
            "firefox'test",
            "firefox\"test",
            "firefox$HOME",
            "app:cmd",
        ] {
            assert!(
                sanitize_launch_query(bad).is_err(),
                "expected {bad:?} to be rejected"
            );
        }
    }

    #[test]
    fn resolves_desktop_entries_and_allowlisted_commands_only() {
        let entries = vec![
            parse_desktop_entry(
                "org.kde.konsole.desktop",
                PathBuf::from("/usr/share/applications/org.kde.konsole.desktop"),
                "[Desktop Entry]\nType=Application\nName=Konsole\nExec=konsole\n",
            )
            .unwrap(),
            parse_desktop_entry(
                "code.desktop",
                PathBuf::from("/usr/share/applications/code.desktop"),
                "[Desktop Entry]\nType=Application\nName=Visual Studio Code\nExec=code %F\n[Desktop Action new-empty-window]\nName=New Empty Window\n",
            )
            .unwrap(),
            parse_desktop_entry(
                "hidden.desktop",
                PathBuf::from("/usr/share/applications/hidden.desktop"),
                "[Desktop Entry]\nType=Application\nName=Hidden Tool\nNoDisplay=true\n",
            )
            .unwrap(),
        ];

        assert_eq!(
            resolve_launch_plan("konsole", &entries).unwrap(),
            LaunchPlan::DesktopEntry {
                desktop_id: "org.kde.konsole.desktop".to_string(),
                path: PathBuf::from("/usr/share/applications/org.kde.konsole.desktop"),
                display_name: "Konsole".to_string(),
            }
        );

        assert_eq!(
            resolve_launch_plan("Visual Studio Code", &entries).unwrap(),
            LaunchPlan::DesktopEntry {
                desktop_id: "code.desktop".to_string(),
                path: PathBuf::from("/usr/share/applications/code.desktop"),
                display_name: "Visual Studio Code".to_string(),
            }
        );

        // NoDisplay entries are never launched.
        assert!(resolve_launch_plan("Hidden Tool", &entries).is_err());

        // Fallback to allowlisted binary works when no desktop file matched.
        assert_eq!(
            resolve_launch_plan("firefox", &entries).unwrap(),
            LaunchPlan::AllowlistedBinary { command: "firefox" }
        );

        // Non-allowlisted dangerous commands are rejected even without shell metacharacters.
        for blocked in ["bash", "sh", "rm", "python3", "curl", "systemctl"] {
            assert!(
                resolve_launch_plan(blocked, &entries).is_err(),
                "expected {blocked:?} to be blocked"
            );
        }
    }

    #[test]
    fn parses_wmctrl_and_xprop_x11_window_list() {
        let active = parse_xprop_active_window("_NET_ACTIVE_WINDOW(WINDOW): window id # 0x4a00007")
            .unwrap();
        assert_eq!(active, "0x4a00007");

        let mut states = HashMap::new();
        states.insert(
            "0x4a00007".to_string(),
            parse_xprop_wm_state(
                "_NET_WM_STATE(ATOM) = _NET_WM_STATE_MAXIMIZED_VERT, _NET_WM_STATE_MAXIMIZED_HORZ",
            ),
        );
        states.insert(
            "0x5000003".to_string(),
            parse_xprop_wm_state("_NET_WM_STATE(ATOM) = _NET_WM_STATE_HIDDEN"),
        );
        states.insert(
            "0x6000001".to_string(),
            parse_xprop_wm_state("_NET_WM_STATE(ATOM) = _NET_WM_STATE_SKIP_TASKBAR"),
        );

        let wmctrl = "\
0x01200004 -1 plasmashell.plasmashell host Desktop — Plasma
0x04a00007  0 Navigator.firefox host Rust Docs — Mozilla Firefox
0x05000003  0 konsole.konsole host ~ : bash — Konsole
0x06000001  0 overlay.overlay host Floating Overlay
";
        let wins = parse_wmctrl_lx_output(wmctrl, Some(&active), &states);
        assert_eq!(wins.len(), 2);
        assert_eq!(wins[0].id, "0x4a00007");
        assert_eq!(wins[0].app, "firefox");
        assert_eq!(wins[0].title, "Rust Docs — Mozilla Firefox");
        assert!(wins[0].active);
        assert!(!wins[0].minimized);
        assert!(wins[0].maximized);

        assert_eq!(wins[1].id, "0x5000003");
        assert_eq!(wins[1].app, "konsole");
        assert!(!wins[1].active);
        assert!(wins[1].minimized);
        assert!(!wins[1].maximized);
    }

    #[test]
    fn matches_windows_by_stable_id_uuid_and_x11_hex_ahead_of_title_and_app() {
        let uuid = "f7d95672-c0e6-40d3-9215-8a0b6f706b70";
        let wins = vec![
            DesktopWindowInfo {
                id: "{11111111-1111-1111-1111-111111111111}".to_string(),
                // Active window whose title literally mentions the other window's UUID/app
                title: format!("Docs about {uuid} — Chrome"),
                app: "google-chrome".to_string(),
                active: true,
                minimized: false,
                maximized: true,
            },
            DesktopWindowInfo {
                id: format!("{{{uuid}}}"),
                // Completely different title and minimized
                title: "Blank New Tab".to_string(),
                app: "google-chrome".to_string(),
                active: false,
                minimized: true,
                maximized: false,
            },
            DesktopWindowInfo {
                id: "0x4a00007".to_string(),
                title: "Terminal".to_string(),
                app: "0x04a00007-helper".to_string(),
                active: false,
                minimized: false,
                maximized: false,
            },
            DesktopWindowInfo {
                id: "0x9999999".to_string(),
                title: "Log viewer 0x04a00007".to_string(),
                app: "0x04a00007".to_string(),
                active: true,
                minimized: false,
                maximized: false,
            },
        ];

        // Exact braced UUID match beats active title substring match even when title changed.
        let braced = select_best_window(&wins, &format!("{{{uuid}}}"), false).unwrap();
        assert_eq!(braced.id, format!("{{{uuid}}}"));

        // Bare UUID without braces matches braced KWin internalId.
        let bare = select_best_window(&wins, uuid, false).unwrap();
        assert_eq!(bare.id, format!("{{{uuid}}}"));

        // Case-insensitive UUID match (uppercase with and without braces).
        let upper = select_best_window(&wins, &uuid.to_ascii_uppercase(), false).unwrap();
        assert_eq!(upper.id, format!("{{{uuid}}}"));
        let upper_braced =
            select_best_window(&wins, &format!("{{{}}}", uuid.to_ascii_uppercase()), false)
                .unwrap();
        assert_eq!(upper_braced.id, format!("{{{uuid}}}"));

        // X11 hex ID match normalizes leading zeroes and case, beating exact app-name match on another window!
        let x11_padded = select_best_window(&wins, "0x04a00007", false).unwrap();
        assert_eq!(x11_padded.id, "0x4a00007");
        let x11_upper = select_best_window(&wins, "0X004A00007", false).unwrap();
        assert_eq!(x11_upper.id, "0x4a00007");
    }

    #[test]
    fn builds_focus_and_restore_kwin_scripts_and_parses_focus_state() {
        let cb = KwinCallbackTarget {
            bus_name: ":1.99",
            object_path: KWIN_CALLBACK_PATH,
            interface: KWIN_CALLBACK_INTERFACE,
            method: KWIN_CALLBACK_METHOD,
            token: "tok-fr",
        };

        let focus_js = build_kwin_script(
            &KwinScriptOperation::FocusAndReportPrevious {
                id: "{f7d95672-c0e6-40d3-9215-8a0b6f706b70}".to_string(),
            },
            &cb,
        );
        assert!(focus_js.contains("prev_active_id"));
        assert!(focus_js.contains("prev_desktop_id"));
        assert!(focus_js.contains("target_was_minimized"));
        assert!(focus_js.contains("active_id"));

        let poll_js = build_kwin_script(&KwinScriptOperation::GetActiveWindowId, &cb);
        assert!(poll_js.contains("activeWindowId()"));
        assert!(poll_js.contains("focus_state"));

        let restore_js = build_kwin_script(
            &KwinScriptOperation::RestoreState {
                prev_active_id: Some("{prev-1}".to_string()),
                prev_desktop_id: Some("desk-2".to_string()),
                re_minimize_id: Some("{target-3}".to_string()),
            },
            &cb,
        );
        assert!(restore_js.contains("\"{prev-1}\""));
        assert!(restore_js.contains("\"desk-2\""));
        assert!(restore_js.contains("\"{target-3}\""));
        assert!(restore_js.contains("workspace.currentDesktop = desk"));

        let payload = parse_kwin_callback_payload(
            r#"{"ok":true,"message":"Focused Tab","focus_state":{"active_id":"{a}","prev_active_id":"{p}","prev_desktop_id":"d1","target_was_minimized":true}}"#,
        )
        .unwrap();
        assert_eq!(
            payload.focus_state,
            Some(KwinFocusState {
                active_id: Some("{a}".to_string()),
                prev_active_id: Some("{p}".to_string()),
                prev_desktop_id: Some("d1".to_string()),
                target_was_minimized: true,
            })
        );
    }
}
