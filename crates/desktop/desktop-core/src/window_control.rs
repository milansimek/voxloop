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
    #[serde(rename = "list_monitors")]
    ListMonitors,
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
            Self::ListMonitors => "list_monitors",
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
            "list_monitors" => Ok(Self::ListMonitors),
            "launch" => Ok(Self::Launch),
            "screenshot" => Ok(Self::Screenshot),
            other => Err(format!(
                "unsupported window action '{other}' (expected minimize_all, restore_all, focus, minimize, maximize, close, list, list_monitors, launch, or screenshot)"
            )),
        }
    }
}

/// Target classification for a remote `WindowAction::Screenshot` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowScreenshotTarget {
    /// Capture the current monitor (`None`, empty, `"monitor"`, or `"screen"`).
    CurrentMonitor,
    /// Capture an explicitly addressed monitor (`"monitor:<SELECTOR>"` or `"screen:<SELECTOR>"`),
    /// independent of mouse pointer position.
    Monitor { selector: String },
    /// Capture all monitors / full desktop (`"full"`, `"all"`, or `"desktop"`).
    FullDesktop,
    /// Capture the currently active window (`"active"` or `"current"`).
    ActiveWindow,
    /// Capture a specific window matched by stable window ID, app name, or title.
    Window { query: String },
}

impl WindowScreenshotTarget {
    /// Placement anchor for the screenshot notice overlay matching this capture target.
    pub const fn notice_anchor(&self) -> ScreenshotNoticeAnchor {
        match self {
            Self::CurrentMonitor | Self::Monitor { .. } | Self::FullDesktop => {
                ScreenshotNoticeAnchor::ScreenCenter
            }
            Self::ActiveWindow | Self::Window { .. } => ScreenshotNoticeAnchor::WindowTopCenter,
        }
    }
}

fn strip_ascii_prefix_ignore_case<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    let head = input.get(..prefix.len())?;
    if head.eq_ignore_ascii_case(prefix) {
        Some(&input[prefix.len()..])
    } else {
        None
    }
}

/// Classify an optional `"screenshot"` action query into a `WindowScreenshotTarget`.
pub fn classify_screenshot_target(query: Option<&str>) -> WindowScreenshotTarget {
    let trimmed = query.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        return WindowScreenshotTarget::CurrentMonitor;
    }
    if let Some(rest) = strip_ascii_prefix_ignore_case(trimmed, "monitor:")
        .or_else(|| strip_ascii_prefix_ignore_case(trimmed, "screen:"))
    {
        let selector = rest.trim();
        if !selector.is_empty() {
            return WindowScreenshotTarget::Monitor {
                selector: selector.to_string(),
            };
        }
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
    ListMonitors,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_label: Option<String>,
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
            WindowActionKind::ListMonitors => Ok(WindowAction::ListMonitors),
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
}

/// Placement anchor mode for the screenshot notice overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenshotNoticeAnchor {
    /// Horizontally centered on the target window and offset `44px` below its top edge
    /// (falling back to vertically centered when the window is shorter than `bubble_h + 44`).
    WindowTopCenter,
    /// Centered both horizontally and vertically inside the target monitor/screen rect.
    ScreenCenter,
}

/// Compute the top-left `(x, y)` coordinates for the screenshot notice overlay anchored to
/// `target_rect = (x, y, width, height)` using `anchor`.
///
/// - [`ScreenshotNoticeAnchor::WindowTopCenter`] centers horizontally on `target_rect` and
///   offsets `44px` below `target_rect.y` (or centers vertically when the target window is
///   shorter than `bubble_h + 44` so tiny windows are never overflowed).
/// - [`ScreenshotNoticeAnchor::ScreenCenter`] centers both horizontally and vertically inside
///   `target_rect`.
///
/// When `bounds_rect` (the containing monitor rect) is provided, clamps `(x, y)` inside
/// `bounds_rect` inset by `12px` so the overlay never clips off-screen.
pub fn compute_screenshot_notice_rect(
    target_rect: (i32, i32, u32, u32),
    bounds_rect: Option<(i32, i32, u32, u32)>,
    bubble_w: u32,
    bubble_h: u32,
    anchor: ScreenshotNoticeAnchor,
) -> (i32, i32) {
    const WINDOW_TOP_OFFSET: i64 = 44;
    const BOUNDS_INSET: i64 = 12;

    let (tx, ty, tw, th) = target_rect;
    let bw_i64 = i64::from(bubble_w);
    let bh_i64 = i64::from(bubble_h);
    let tw_i64 = i64::from(tw);
    let th_i64 = i64::from(th);

    let mut x = i64::from(tx) + (tw_i64 - bw_i64) / 2;
    let mut y = match anchor {
        ScreenshotNoticeAnchor::WindowTopCenter => {
            if th_i64 >= bh_i64 + WINDOW_TOP_OFFSET {
                i64::from(ty) + WINDOW_TOP_OFFSET
            } else {
                i64::from(ty) + (th_i64 - bh_i64) / 2
            }
        }
        ScreenshotNoticeAnchor::ScreenCenter => i64::from(ty) + (th_i64 - bh_i64) / 2,
    };

    if let Some((bx, by, bounds_w, bounds_h)) = bounds_rect {
        let min_x = i64::from(bx) + BOUNDS_INSET;
        let max_x = i64::from(bx) + i64::from(bounds_w) - bw_i64 - BOUNDS_INSET;
        x = if min_x <= max_x {
            x.clamp(min_x, max_x)
        } else {
            i64::from(bx) + (i64::from(bounds_w) - bw_i64) / 2
        };

        let min_y = i64::from(by) + BOUNDS_INSET;
        let max_y = i64::from(by) + i64::from(bounds_h) - bh_i64 - BOUNDS_INSET;
        y = if min_y <= max_y {
            y.clamp(min_y, max_y)
        } else {
            i64::from(by) + (i64::from(bounds_h) - bh_i64) / 2
        };
    }

    (
        x.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        y.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
    )
}

fn default_monitor_scale() -> f64 {
    1.0
}

/// Snapshot of a single connected desktop monitor returned by `list_monitors`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesktopMonitorInfo {
    pub name: String,
    #[serde(default)]
    pub model: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default = "default_monitor_scale")]
    pub scale: f64,
    #[serde(default)]
    pub portrait: bool,
    #[serde(default)]
    pub active: bool,
}

/// Sort connected monitors deterministically by `(x, y, name)`.
pub fn sort_monitors(monitors: &mut [DesktopMonitorInfo]) {
    monitors.sort_by(|a, b| {
        a.x.cmp(&b.x)
            .then_with(|| a.y.cmp(&b.y))
            .then_with(|| a.name.cmp(&b.name))
    });
}

fn monitor_is_portrait(m: &DesktopMonitorInfo) -> bool {
    m.portrait || m.height > m.width
}

fn format_monitor_brief(m: &DesktopMonitorInfo) -> String {
    let orient = if monitor_is_portrait(m) {
        "portrait"
    } else {
        "landscape"
    };
    format!("{} ({}x{}, {orient})", m.name, m.width, m.height)
}

fn format_monitor_list(monitors: &[&DesktopMonitorInfo]) -> String {
    monitors
        .iter()
        .map(|m| format_monitor_brief(m))
        .collect::<Vec<_>>()
        .join(", ")
}

fn parse_geometry_selector(raw: &str) -> Option<(u32, u32)> {
    let trimmed = raw.trim();
    let sep = if trimmed.contains('×') {
        '×'
    } else if trimmed.contains('x') {
        'x'
    } else if trimmed.contains('X') {
        'X'
    } else {
        return None;
    };
    let (w_str, h_str) = trimmed.split_once(sep)?;
    let w: u32 = w_str.trim().parse().ok()?;
    let h: u32 = h_str.trim().parse().ok()?;
    if w == 0 || h == 0 {
        return None;
    }
    Some((w, h))
}

fn monitor_matches_geometry(m: &DesktopMonitorInfo, target_w: u32, target_h: u32) -> bool {
    if m.width == target_w && m.height == target_h {
        return true;
    }
    let scale = if m.scale.is_finite() && m.scale > 0.0 {
        m.scale
    } else {
        1.0
    };
    let phys_w = (f64::from(m.width) * scale).round() as u32;
    let phys_h = (f64::from(m.height) * scale).round() as u32;
    phys_w == target_w && phys_h == target_h
}

/// Resolve an explicit monitor selector (`DP-2`, `2160x3840`, `portrait`, `2`, model substring)
/// against a slice of discovered monitors.
///
/// Matching tiers:
/// - Tier 0: Exact case-insensitive output `name` match (`DP-2`, `HDMI-A-1`).
/// - Tier 1: Exact geometry `WxH` (or `W×H`) matching logical or scaled physical pixels.
/// - Tier 2: Orientation keyword (`portrait` / `vertical`, `landscape` / `horizontal`).
/// - Tier 3: 1-based index into spatially sorted monitors (`1`, `2`, ...) OR unique
///   case-insensitive substring match on `name` or `model`.
pub fn select_best_monitor<'a>(
    monitors: &'a [DesktopMonitorInfo],
    selector: &str,
) -> Result<&'a DesktopMonitorInfo, String> {
    if monitors.is_empty() {
        return Err("No connected monitors discovered".to_string());
    }

    let mut sorted: Vec<&'a DesktopMonitorInfo> = monitors.iter().collect();
    sorted.sort_by(|a, b| {
        a.x.cmp(&b.x)
            .then_with(|| a.y.cmp(&b.y))
            .then_with(|| a.name.cmp(&b.name))
    });

    let trimmed = selector.trim();
    if trimmed.is_empty() {
        return Err(format!(
            "Monitor selector must not be empty. Available monitors: {}",
            format_monitor_list(&sorted)
        ));
    }

    // Tier 0: exact case-insensitive output name match.
    if let Some(&m) = sorted
        .iter()
        .find(|m| m.name.eq_ignore_ascii_case(trimmed))
    {
        return Ok(m);
    }

    // Tier 1: exact geometry match (logical or scaled physical WxH / W×H).
    if let Some((w, h)) = parse_geometry_selector(trimmed) {
        let geom_matches: Vec<&'a DesktopMonitorInfo> = sorted
            .iter()
            .copied()
            .filter(|m| monitor_matches_geometry(m, w, h))
            .collect();
        match geom_matches.as_slice() {
            [only] => return Ok(*only),
            many if many.len() > 1 => {
                let names = many
                    .iter()
                    .map(|m| m.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(format!(
                    "Multiple monitors share geometry '{trimmed}': {names}. Specify an output name (e.g. monitor:{}).",
                    many[0].name
                ));
            }
            _ => {}
        }
    }

    let sel_lc = trimmed.to_ascii_lowercase();

    // Tier 2: orientation keyword.
    if matches!(
        sel_lc.as_str(),
        "portrait" | "vertical" | "landscape" | "horizontal"
    ) {
        let want_portrait = matches!(sel_lc.as_str(), "portrait" | "vertical");
        let orient_matches: Vec<&'a DesktopMonitorInfo> = sorted
            .iter()
            .copied()
            .filter(|m| {
                if want_portrait {
                    monitor_is_portrait(m)
                } else {
                    !m.portrait && m.width >= m.height
                }
            })
            .collect();
        return match orient_matches.as_slice() {
            [only] => Ok(*only),
            many if many.len() > 1 => Err(format!(
                "Multiple {sel_lc} monitors found: {}. Specify an output name (e.g. monitor:{}).",
                format_monitor_list(many),
                many[0].name
            )),
            _ => Err(format!(
                "No {sel_lc} monitor found. Available monitors: {}",
                format_monitor_list(&sorted)
            )),
        };
    }

    // Tier 3a: 1-based index into sorted monitors.
    if trimmed.chars().all(|c| c.is_ascii_digit()) {
        if let Ok(index) = trimmed.parse::<usize>()
            && index >= 1
            && index <= sorted.len()
        {
            return Ok(sorted[index - 1]);
        }
        return Err(format!(
            "Monitor index '{trimmed}' is out of range (expected 1..={}). Available monitors: {}",
            sorted.len(),
            format_monitor_list(&sorted)
        ));
    }

    // Tier 3b: case-insensitive substring match on name or model.
    let sub_matches: Vec<&'a DesktopMonitorInfo> = sorted
        .iter()
        .copied()
        .filter(|m| {
            m.name.to_ascii_lowercase().contains(&sel_lc)
                || m.model.to_ascii_lowercase().contains(&sel_lc)
        })
        .collect();
    match sub_matches.as_slice() {
        [only] => Ok(*only),
        many if many.len() > 1 => {
            let names = many
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            Err(format!(
                "Monitor selector '{trimmed}' is ambiguous; matched: {names}. Specify an exact output name (e.g. monitor:{}).",
                many[0].name
            ))
        }
        _ => Err(format!(
            "No monitor matching '{trimmed}'. Available monitors: {}",
            format_monitor_list(&sorted)
        )),
    }
}

/// Result payload posted back to `POST /api/v1/voice/desktop/window/result`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowActionResult {
    pub id: String,
    pub ok: bool,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<Vec<DesktopWindowInfo>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitors: Option<Vec<DesktopMonitorInfo>>,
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
            monitors: None,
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
            monitors: None,
            attachment_id: None,
            screenshot_base64: None,
            screenshot_mime: None,
            screenshot_filename: None,
        }
    }

    pub fn ok_monitors(
        id: impl Into<String>,
        message: impl Into<String>,
        monitors: Vec<DesktopMonitorInfo>,
    ) -> Self {
        Self {
            id: id.into(),
            ok: true,
            message: message.into(),
            windows: None,
            monitors: Some(monitors),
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
            monitors: None,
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
            monitors: None,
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
    ListMonitors,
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
    PositionWindowByTitle {
        title: String,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    },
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KwinCallbackPayload {
    pub ok: bool,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<Vec<DesktopWindowInfo>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitors: Option<Vec<DesktopMonitorInfo>>,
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
        var out = {
            id: String(w.internalId),
            title: String(w.caption || ""),
            app: windowApp(w),
            active: Boolean(w.active),
            minimized: Boolean(w.minimized),
            maximized: isMaximized(w)
        };
        try {
            var geom = w.frameGeometry;
            if (geom) {
                var gx = Math.round(Number(geom.x || 0));
                var gy = Math.round(Number(geom.y || 0));
                var gw = Math.max(0, Math.round(Number(geom.width || 0)));
                var gh = Math.max(0, Math.round(Number(geom.height || 0)));
                if (isFinite(gx) && isFinite(gy) && isFinite(gw) && isFinite(gh)) {
                    out.x = gx;
                    out.y = gy;
                    out.width = gw;
                    out.height = gh;
                }
            }
        } catch (_) {}
        return out;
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
        KwinScriptOperation::ListMonitors => r#"        function combineMonitorModel(manufacturer, model) {
            var mfg = String(manufacturer || "").trim();
            var mdl = String(model || "").trim();
            if (!mfg) return mdl;
            if (!mdl) return mfg;
            var mfgLc = mfg.toLowerCase();
            var mdlLc = mdl.toLowerCase();
            if (mdlLc === mfgLc || mdlLc.indexOf(mfgLc) === 0) return mdl;
            if (mfgLc.indexOf(mdlLc) === 0) return mfg;
            var mfgFirst = mfgLc.split(/\s+/)[0];
            if (mfgFirst && mfgFirst.length >= 2 && (mdlLc === mfgFirst || mdlLc.indexOf(mfgFirst + " ") === 0)) {
                return mdl;
            }
            return mfg + " " + mdl;
        }
        var screens = workspace.screens || [];
        var activeName = "";
        try {
            if (workspace.activeScreen && workspace.activeScreen.name) {
                activeName = String(workspace.activeScreen.name);
            }
        } catch (_) {}
        var monitors = [];
        for (var i = 0; i < screens.length; i++) {
            var s = screens[i];
            if (!s) continue;
            var name = String(s.name || "").trim();
            if (!name) continue;
            var geom = s.geometry || {};
            var x = Math.round(Number(geom.x || 0));
            var y = Math.round(Number(geom.y || 0));
            var width = Math.max(0, Math.round(Number(geom.width || 0)));
            var height = Math.max(0, Math.round(Number(geom.height || 0)));
            var scale = Number(s.devicePixelRatio);
            if (!isFinite(scale) || scale <= 0) scale = 1.0;
            monitors.push({
                name: name,
                model: combineMonitorModel(s.manufacturer, s.model),
                x: x,
                y: y,
                width: width,
                height: height,
                scale: scale,
                portrait: height > width,
                active: Boolean(activeName && activeName === name)
            });
        }
        result = { ok: true, message: "Listed " + monitors.length + " monitor(s)", monitors: monitors };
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
        KwinScriptOperation::PositionWindowByTitle {
            title,
            x,
            y,
            width,
            height,
        } => {
            let title_lit = js_literal(title);
            format!(
                r#"        var targetTitle = {title_lit};
        var targetX = {x};
        var targetY = {y};
        var targetW = {width};
        var targetH = {height};
        var list = workspace.windowList();
        var matched = null;
        for (var i = 0; i < list.length; i++) {{
            var w = list[i];
            if (!w) continue;
            if (String(w.caption || "") === targetTitle) {{
                matched = w;
                break;
            }}
        }}
        if (!matched) {{
            result = {{ ok: false, message: "Window not found: " + targetTitle }};
        }} else {{
            matched.keepAbove = true;
            matched.skipTaskbar = true;
            matched.skipPager = true;
            matched.skipSwitcher = true;
            matched.onAllDesktops = true;
            var g = Object.assign({{}}, matched.frameGeometry);
            g.x = targetX;
            g.y = targetY;
            g.width = targetW;
            g.height = targetH;
            matched.frameGeometry = g;
            var after = matched.frameGeometry || g;
            result = {{
                ok: true,
                message: "Positioned " + targetTitle + " at " + Math.round(Number(after.x || 0)) + "," + Math.round(Number(after.y || 0)) + " " + Math.round(Number(after.width || 0)) + "x" + Math.round(Number(after.height || 0))
            }};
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
            x: None,
            y: None,
            width: None,
            height: None,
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

fn parse_xrandr_geometry(token: &str) -> Option<(u32, u32, i32, i32)> {
    let (w_str, rest) = token.split_once('x')?;
    let width: u32 = w_str.parse().ok()?;
    if width == 0 {
        return None;
    }
    let x_sign_idx = rest.find(['+', '-'])?;
    let height: u32 = rest[..x_sign_idx].parse().ok()?;
    if height == 0 {
        return None;
    }
    let offsets = &rest[x_sign_idx..];
    let x_start = offsets.strip_prefix('+').unwrap_or(offsets);
    let search_from = usize::from(x_start.starts_with('-'));
    let y_rel = x_start[search_from..].find(['+', '-'])?;
    let y_split = search_from + y_rel;
    let x: i32 = x_start[..y_split].parse().ok()?;
    let y_raw = &x_start[y_split..];
    let y_str = y_raw.strip_prefix('+').unwrap_or(y_raw);
    let y: i32 = y_str.parse().ok()?;
    Some((width, height, x, y))
}

/// Parse `xrandr --query` stdout into deterministically sorted connected `DesktopMonitorInfo` entries.
pub fn parse_xrandr_monitors(output: &str) -> Vec<DesktopMonitorInfo> {
    let mut monitors = Vec::new();
    for line in output.lines() {
        if line.is_empty() || line.starts_with(char::is_whitespace) {
            continue;
        }
        let mut tokens = line.split_whitespace();
        let Some(name) = tokens.next() else {
            continue;
        };
        let Some(status) = tokens.next() else {
            continue;
        };
        if status != "connected" {
            continue;
        }

        let mut active = false;
        let mut geometry: Option<(u32, u32, i32, i32)> = None;
        for token in tokens {
            if token.starts_with('(') {
                break;
            }
            if token == "primary" {
                active = true;
                continue;
            }
            if geometry.is_none()
                && let Some(parsed) = parse_xrandr_geometry(token)
            {
                geometry = Some(parsed);
            }
        }

        let Some((width, height, x, y)) = geometry else {
            continue;
        };

        monitors.push(DesktopMonitorInfo {
            name: name.to_string(),
            model: String::new(),
            x,
            y,
            width,
            height,
            scale: 1.0,
            portrait: height > width,
            active,
        });
    }

    sort_monitors(&mut monitors);
    monitors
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
                x: None,
                y: None,
                width: None,
                height: None,
            },
            DesktopWindowInfo {
                id: "{2}".to_string(),
                title: "Rust Docs — Mozilla Firefox".to_string(),
                app: "firefox".to_string(),
                active: false,
                minimized: true,
                maximized: false,
                x: None,
                y: None,
                width: None,
                height: None,
            },
            DesktopWindowInfo {
                id: "{3}".to_string(),
                title: "GitHub — Mozilla Firefox".to_string(),
                app: "firefox".to_string(),
                active: true,
                minimized: false,
                maximized: true,
                x: None,
                y: None,
                width: None,
                height: None,
            },
            DesktopWindowInfo {
                id: "{4}".to_string(),
                title: "~ : bash — Konsole".to_string(),
                app: "org.kde.konsole".to_string(),
                active: false,
                minimized: false,
                maximized: false,
                x: None,
                y: None,
                width: None,
                height: None,
            },
            DesktopWindowInfo {
                id: "{5}".to_string(),
                title: "notes.md — Visual Studio Code".to_string(),
                app: "code".to_string(),
                active: false,
                minimized: false,
                maximized: false,
                x: None,
                y: None,
                width: None,
                height: None,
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
                r#"{"id":"wact-7b","action":"list_monitors","target_device":"linux-desk","created_at":"2026-01-01T00:00:00Z"}"#,
                WindowAction::ListMonitors,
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
                r#"{"id":"wact-8b2","action":"screenshot","target_device":"linux-desk","query":"monitor:DP-2","created_at":"2026-01-01T00:00:00Z"}"#,
                WindowAction::Screenshot {
                    target: WindowScreenshotTarget::Monitor {
                        selector: "DP-2".to_string(),
                    },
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

        // Explicit monitor selectors (`monitor:<SELECTOR>` / `screen:<SELECTOR>`).
        assert_eq!(
            classify_screenshot_target(Some("monitor:DP-2")),
            WindowScreenshotTarget::Monitor {
                selector: "DP-2".to_string()
            }
        );
        assert_eq!(
            classify_screenshot_target(Some("  MONITOR: portrait  ")),
            WindowScreenshotTarget::Monitor {
                selector: "portrait".to_string()
            }
        );
        assert_eq!(
            classify_screenshot_target(Some("Screen:2160x3840")),
            WindowScreenshotTarget::Monitor {
                selector: "2160x3840".to_string()
            }
        );
        assert_eq!(
            classify_screenshot_target(Some("monitor:2")),
            WindowScreenshotTarget::Monitor {
                selector: "2".to_string()
            }
        );
        assert_eq!(
            classify_screenshot_target(Some("monitor:   ")),
            WindowScreenshotTarget::CurrentMonitor
        );
        // Window titles containing "portrait" without a monitor:/screen: prefix stay Window targets.
        assert_eq!(
            classify_screenshot_target(Some("Portrait Studio")),
            WindowScreenshotTarget::Window {
                query: "Portrait Studio".to_string()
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
                x: None,
                y: None,
                width: None,
                height: None,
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
                x: None,
                y: None,
                width: None,
                height: None,
            },
            DesktopWindowInfo {
                id: format!("{{{uuid}}}"),
                // Completely different title and minimized
                title: "Blank New Tab".to_string(),
                app: "google-chrome".to_string(),
                active: false,
                minimized: true,
                maximized: false,
                x: None,
                y: None,
                width: None,
                height: None,
            },
            DesktopWindowInfo {
                id: "0x4a00007".to_string(),
                title: "Terminal".to_string(),
                app: "0x04a00007-helper".to_string(),
                active: false,
                minimized: false,
                maximized: false,
                x: None,
                y: None,
                width: None,
                height: None,
            },
            DesktopWindowInfo {
                id: "0x9999999".to_string(),
                title: "Log viewer 0x04a00007".to_string(),
                app: "0x04a00007".to_string(),
                active: true,
                minimized: false,
                maximized: false,
                x: None,
                y: None,
                width: None,
                height: None,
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

    fn sample_monitors() -> Vec<DesktopMonitorInfo> {
        vec![
            DesktopMonitorInfo {
                name: "DP-2".to_string(),
                model: "DELL U2723QE".to_string(),
                x: 3840,
                y: 0,
                width: 1440,
                height: 2560,
                scale: 1.5,
                portrait: true,
                active: false,
            },
            DesktopMonitorInfo {
                name: "DP-1".to_string(),
                model: "Samsung Odyssey G8".to_string(),
                x: 0,
                y: 0,
                width: 3840,
                height: 2160,
                scale: 1.0,
                portrait: false,
                active: true,
            },
            DesktopMonitorInfo {
                name: "HDMI-A-1".to_string(),
                model: "LG ULTRAGEAR".to_string(),
                x: 5280,
                y: 200,
                width: 2560,
                height: 1440,
                scale: 1.0,
                portrait: false,
                active: false,
            },
        ]
    }

    #[test]
    fn selects_best_monitor_across_all_tiers_and_reports_ambiguity() {
        let mut mons = sample_monitors();

        // Unsorted input still sorts deterministically for 1-based index selection.
        assert_eq!(select_best_monitor(&mons, "1").unwrap().name, "DP-1");
        assert_eq!(select_best_monitor(&mons, "2").unwrap().name, "DP-2");
        assert_eq!(select_best_monitor(&mons, "3").unwrap().name, "HDMI-A-1");
        let idx_err = select_best_monitor(&mons, "4").unwrap_err();
        assert!(idx_err.contains("out of range"), "got: {idx_err}");
        assert!(idx_err.contains("DP-1"), "got: {idx_err}");

        sort_monitors(&mut mons);
        assert_eq!(
            mons.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
            vec!["DP-1", "DP-2", "HDMI-A-1"]
        );

        // Tier 0: exact case-insensitive output name.
        assert_eq!(select_best_monitor(&mons, "DP-2").unwrap().name, "DP-2");
        assert_eq!(
            select_best_monitor(&mons, "hdmi-a-1").unwrap().name,
            "HDMI-A-1"
        );

        // Tier 1: exact geometry (logical and scaled physical, ASCII 'x' and Unicode '×').
        assert_eq!(
            select_best_monitor(&mons, "1440x2560").unwrap().name,
            "DP-2"
        );
        // Physical pixels: 1440 * 1.5 = 2160, 2560 * 1.5 = 3840.
        assert_eq!(
            select_best_monitor(&mons, "2160x3840").unwrap().name,
            "DP-2"
        );
        assert_eq!(
            select_best_monitor(&mons, "2160×3840").unwrap().name,
            "DP-2"
        );
        assert_eq!(
            select_best_monitor(&mons, "3840X2160").unwrap().name,
            "DP-1"
        );

        // Tier 2: orientation keywords.
        assert_eq!(select_best_monitor(&mons, "portrait").unwrap().name, "DP-2");
        assert_eq!(select_best_monitor(&mons, "VERTICAL").unwrap().name, "DP-2");
        // Multiple landscape monitors -> clear disambiguation error with output names & geometries.
        let land_err = select_best_monitor(&mons, "landscape").unwrap_err();
        assert!(land_err.contains("DP-1"), "got: {land_err}");
        assert!(land_err.contains("HDMI-A-1"), "got: {land_err}");
        assert!(land_err.contains("3840x2160"), "got: {land_err}");

        // Multiple portrait monitors -> clear disambiguation error.
        let mut two_portraits = mons.clone();
        two_portraits.push(DesktopMonitorInfo {
            name: "DP-3".to_string(),
            model: "Side Panel".to_string(),
            x: 7840,
            y: 0,
            width: 1440,
            height: 2560,
            scale: 1.5,
            portrait: true,
            active: false,
        });
        let port_err = select_best_monitor(&two_portraits, "portrait").unwrap_err();
        assert!(port_err.contains("DP-2"), "got: {port_err}");
        assert!(port_err.contains("DP-3"), "got: {port_err}");
        let dup_geom_err = select_best_monitor(&two_portraits, "2160x3840").unwrap_err();
        assert!(dup_geom_err.contains("DP-2"), "got: {dup_geom_err}");
        assert!(dup_geom_err.contains("DP-3"), "got: {dup_geom_err}");

        // Tier 3b: unique model or name substring.
        assert_eq!(select_best_monitor(&mons, "u2723qe").unwrap().name, "DP-2");
        assert_eq!(select_best_monitor(&mons, "odyssey").unwrap().name, "DP-1");
        assert_eq!(
            select_best_monitor(&mons, "ultragear").unwrap().name,
            "HDMI-A-1"
        );
        // Ambiguous substring ("DP-" matches DP-1 and DP-2).
        let ambig_err = select_best_monitor(&mons, "dp-").unwrap_err();
        assert!(ambig_err.contains("DP-1"), "got: {ambig_err}");
        assert!(ambig_err.contains("DP-2"), "got: {ambig_err}");

        // Miss lists all discovered monitors with geometry and orientation.
        let miss_err = select_best_monitor(&mons, "projector").unwrap_err();
        assert!(miss_err.contains("DP-1 (3840x2160, landscape)"), "got: {miss_err}");
        assert!(miss_err.contains("DP-2 (1440x2560, portrait)"), "got: {miss_err}");
        assert!(
            miss_err.contains("HDMI-A-1 (2560x1440, landscape)"),
            "got: {miss_err}"
        );
    }

    #[test]
    fn parses_xrandr_query_monitors_and_sorts_deterministically() {
        let xrandr = "\
Screen 0: minimum 320 x 200, current 7920 x 3840, maximum 16384 x 16384
DP-2 connected 2160x3840+3840+0 left (normal left inverted right x axis y axis) 340mm x 600mm
   3840x2160     60.00*+  50.00
   2560x1440     59.95
DP-3 disconnected (normal left inverted right x axis y axis)
DP-4 connected (normal left inverted right x axis y axis)
   1920x1080     60.00 +
HDMI-A-1 connected 1920x1080-1920+0 (normal left inverted right x axis y axis) 527mm x 296mm
   1920x1080     60.00*+
DP-1 connected primary 3840x2160+0+0 (normal left inverted right x axis y axis) 600mm x 340mm
   3840x2160     60.00*+
";

        let mons = parse_xrandr_monitors(xrandr);
        assert_eq!(mons.len(), 3);

        // Sorted by (x, y, name): HDMI-A-1 (-1920,0), DP-1 (0,0), DP-2 (3840,0).
        assert_eq!(mons[0].name, "HDMI-A-1");
        assert_eq!((mons[0].x, mons[0].y, mons[0].width, mons[0].height), (-1920, 0, 1920, 1080));
        assert!(!mons[0].portrait);
        assert!(!mons[0].active);

        assert_eq!(mons[1].name, "DP-1");
        assert_eq!((mons[1].x, mons[1].y, mons[1].width, mons[1].height), (0, 0, 3840, 2160));
        assert!(!mons[1].portrait);
        assert!(mons[1].active);

        assert_eq!(mons[2].name, "DP-2");
        assert_eq!((mons[2].x, mons[2].y, mons[2].width, mons[2].height), (3840, 0, 2160, 3840));
        assert!(mons[2].portrait);
        assert!(!mons[2].active);
        assert_eq!(mons[2].scale, 1.0);
    }

    #[test]
    fn builds_kwin_list_monitors_script_and_parses_callback_payload() {
        assert_eq!(
            WindowActionKind::from_str("list_monitors").unwrap(),
            WindowActionKind::ListMonitors
        );
        assert_eq!(WindowActionKind::ListMonitors.as_str(), "list_monitors");
        assert!(!WindowActionKind::ListMonitors.requires_query());

        let cb = KwinCallbackTarget {
            bus_name: ":1.77",
            object_path: KWIN_CALLBACK_PATH,
            interface: KWIN_CALLBACK_INTERFACE,
            method: KWIN_CALLBACK_METHOD,
            token: "tok-mon",
        };
        let js = build_kwin_script(&KwinScriptOperation::ListMonitors, &cb);
        assert!(js.contains("workspace.screens"));
        assert!(js.contains("workspace.activeScreen"));
        assert!(js.contains("s.devicePixelRatio"));
        assert!(js.contains("s.manufacturer"));
        assert!(js.contains("s.model"));
        assert!(js.contains("portrait: height > width"));
        assert!(js.contains("callDBus(\":1.77\""));

        let payload = parse_kwin_callback_payload(
            r#"{"ok":true,"message":"Listed 2 monitor(s)","monitors":[{"name":"DP-1","model":"DELL U2723QE","x":0,"y":0,"width":3840,"height":2160,"scale":1.0,"portrait":false,"active":true},{"name":"DP-2","x":3840,"y":0,"width":2160,"height":3840,"portrait":true}]}"#,
        )
        .unwrap();
        assert!(payload.ok);
        let mons = payload.monitors.expect("monitors array present");
        assert_eq!(mons.len(), 2);
        assert_eq!(mons[0].name, "DP-1");
        assert_eq!(mons[0].model, "DELL U2723QE");
        assert!(mons[0].active);
        assert_eq!(mons[1].name, "DP-2");
        assert_eq!(mons[1].model, "");
        assert_eq!(mons[1].scale, 1.0);
        assert!(mons[1].portrait);
        assert!(!mons[1].active);

        let result = WindowActionResult::ok_monitors("wact-m1", "Listed 2 monitor(s)", mons.clone());
        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains("\"monitors\":["));
        assert!(!json.contains("\"windows\""));
        let roundtrip: WindowActionResult = serde_json::from_str(&json).unwrap();
        assert_eq!(roundtrip, result);
    }

    #[test]
    fn maps_screenshot_targets_to_expected_notice_anchors() {
        assert_eq!(
            WindowScreenshotTarget::CurrentMonitor.notice_anchor(),
            ScreenshotNoticeAnchor::ScreenCenter
        );
        assert_eq!(
            WindowScreenshotTarget::Monitor {
                selector: "DP-2".to_string()
            }
            .notice_anchor(),
            ScreenshotNoticeAnchor::ScreenCenter
        );
        assert_eq!(
            WindowScreenshotTarget::FullDesktop.notice_anchor(),
            ScreenshotNoticeAnchor::ScreenCenter
        );
        assert_eq!(
            WindowScreenshotTarget::ActiveWindow.notice_anchor(),
            ScreenshotNoticeAnchor::WindowTopCenter
        );
        assert_eq!(
            WindowScreenshotTarget::Window {
                query: "firefox".to_string()
            }
            .notice_anchor(),
            ScreenshotNoticeAnchor::WindowTopCenter
        );
    }

    #[test]
    fn computes_screenshot_notice_rect_for_window_top_center_and_screen_center() {
        let w = crate::SCREENSHOT_NOTICE_WIDTH;
        let h = crate::SCREENSHOT_NOTICE_HEIGHT;
        let landscape = (0, 0, 1920, 1080);
        let portrait = (3840, 0, 2160, 3840);

        // Standard window: horizontally centered on target window, 44px below top edge.
        assert_eq!(
            compute_screenshot_notice_rect(
                (100, 200, 1200, 800),
                Some(landscape),
                w,
                h,
                ScreenshotNoticeAnchor::WindowTopCenter,
            ),
            (100 + (1200 - w as i32) / 2, 200 + 44)
        );

        // Narrow window: still horizontally centered on target window, 44px below top edge.
        assert_eq!(
            compute_screenshot_notice_rect(
                (500, 300, 200, 400),
                Some(landscape),
                w,
                h,
                ScreenshotNoticeAnchor::WindowTopCenter,
            ),
            (500 + (200 - w as i32) / 2, 300 + 44)
        );

        // Tiny/short window (height < h + 44): centered vertically over the window so it does not
        // overflow below the window.
        assert_eq!(
            compute_screenshot_notice_rect(
                (500, 300, 200, 100),
                Some(landscape),
                w,
                h,
                ScreenshotNoticeAnchor::WindowTopCenter,
            ),
            (500 + (200 - w as i32) / 2, 300 + (100 - h as i32) / 2)
        );

        // Tiny window near top-left edge gets clamped inside monitor bounds inset by 12px.
        assert_eq!(
            compute_screenshot_notice_rect(
                (0, 0, 150, 80),
                Some(landscape),
                w,
                h,
                ScreenshotNoticeAnchor::WindowTopCenter,
            ),
            (12, 12)
        );

        // Full landscape monitor: ScreenCenter places horizontally and vertically centered.
        assert_eq!(
            compute_screenshot_notice_rect(
                landscape,
                Some(landscape),
                w,
                h,
                ScreenshotNoticeAnchor::ScreenCenter,
            ),
            ((1920 - w as i32) / 2, (1080 - h as i32) / 2)
        );

        // Full portrait 2160x3840 monitor at x=3840, y=0: ScreenCenter places dead center on that monitor.
        assert_eq!(
            compute_screenshot_notice_rect(
                portrait,
                Some(portrait),
                w,
                h,
                ScreenshotNoticeAnchor::ScreenCenter,
            ),
            (3840 + (2160 - w as i32) / 2, (3840 - h as i32) / 2)
        );

        // Window extending off right/top edge of portrait monitor gets clamped inset by 12px.
        assert_eq!(
            compute_screenshot_notice_rect(
                (5800, -40, 600, 400),
                Some(portrait),
                w,
                h,
                ScreenshotNoticeAnchor::WindowTopCenter,
            ),
            (3840 + 2160 - w as i32 - 12, 12)
        );

        // Window extending off left/bottom edge of portrait monitor gets clamped inset by 12px.
        assert_eq!(
            compute_screenshot_notice_rect(
                (3700, 3820, 200, 200),
                Some(portrait),
                w,
                h,
                ScreenshotNoticeAnchor::WindowTopCenter,
            ),
            (3840 + 12, 3840 - h as i32 - 12)
        );

        // Without monitor bounds, raw placement is preserved without clamping.
        assert_eq!(
            compute_screenshot_notice_rect(
                (-50, -30, 600, 400),
                None,
                w,
                h,
                ScreenshotNoticeAnchor::WindowTopCenter,
            ),
            (-50 + (600 - w as i32) / 2, -30 + 44)
        );
    }

    #[test]
    fn builds_kwin_position_window_by_title_and_extracts_frame_geometry() {
        let cb = KwinCallbackTarget {
            bus_name: ":1.88",
            object_path: KWIN_CALLBACK_PATH,
            interface: KWIN_CALLBACK_INTERFACE,
            method: KWIN_CALLBACK_METHOD,
            token: "tok-pos",
        };

        let list_js = build_kwin_script(&KwinScriptOperation::List, &cb);
        assert!(list_js.contains("w.frameGeometry"));
        assert!(list_js.contains("out.x = gx"));
        assert!(list_js.contains("out.y = gy"));
        assert!(list_js.contains("out.width = gw"));
        assert!(list_js.contains("out.height = gh"));

        // Verify DesktopWindowInfo deserializes optional geometry fields from KWin callback JSON.
        let list_payload = parse_kwin_callback_payload(
            r#"{"ok":true,"message":"Listed 2 window(s)","windows":[{"id":"{1}","title":"Browser","app":"firefox","active":true,"minimized":false,"maximized":false,"x":3840,"y":120,"width":2160,"height":1800},{"id":"{2}","title":"Shell","app":"konsole","active":false,"minimized":true,"maximized":false}]}"#,
        )
        .unwrap();
        let wins = list_payload.windows.expect("windows array present");
        assert_eq!(wins.len(), 2);
        assert_eq!(
            (wins[0].x, wins[0].y, wins[0].width, wins[0].height),
            (Some(3840), Some(120), Some(2160), Some(1800))
        );
        assert_eq!(
            (wins[1].x, wins[1].y, wins[1].width, wins[1].height),
            (None, None, None, None)
        );

        let pos_js = build_kwin_script(
            &KwinScriptOperation::PositionWindowByTitle {
                title: "VoxLoop Screenshot Notice".to_string(),
                x: 4724,
                y: 1858,
                width: crate::SCREENSHOT_NOTICE_WIDTH,
                height: crate::SCREENSHOT_NOTICE_HEIGHT,
            },
            &cb,
        );
        assert!(pos_js.contains("var targetTitle = \"VoxLoop Screenshot Notice\";"));
        assert!(pos_js.contains("var targetX = 4724;"));
        assert!(pos_js.contains("var targetY = 1858;"));
        assert!(pos_js.contains(&format!("var targetW = {};", crate::SCREENSHOT_NOTICE_WIDTH)));
        assert!(pos_js.contains(&format!("var targetH = {};", crate::SCREENSHOT_NOTICE_HEIGHT)));
        assert!(pos_js.contains("String(w.caption || \"\") === targetTitle"));
        assert!(!pos_js.contains("indexOf(\"voxloop\")"));
        assert!(pos_js.contains("matched.keepAbove = true;"));
        assert!(pos_js.contains("matched.skipTaskbar = true;"));
        assert!(pos_js.contains("matched.skipPager = true;"));
        assert!(pos_js.contains("matched.skipSwitcher = true;"));
        assert!(pos_js.contains("matched.onAllDesktops = true;"));
        assert!(pos_js.contains("var g = Object.assign({}, matched.frameGeometry);"));
        assert!(pos_js.contains("g.x = targetX;"));
        assert!(pos_js.contains("g.y = targetY;"));
        assert!(pos_js.contains("g.width = targetW;"));
        assert!(pos_js.contains("g.height = targetH;"));
        assert!(pos_js.contains("matched.frameGeometry = g;"));
        assert!(pos_js.contains("callDBus(\":1.88\""));

        // Verify from_label deserializes cleanly on WindowActionEvent.
        let ev = parse_window_action_event(
            r#"{"id":"wact-lbl","action":"screenshot","target_device":"linux-desk","from_peer":"agent-1","from_label":"Code Assistant","created_at":"2026-01-01T00:00:00Z"}"#,
        )
        .unwrap();
        assert_eq!(ev.from_peer.as_deref(), Some("agent-1"));
        assert_eq!(ev.from_label.as_deref(), Some("Code Assistant"));
    }
}
