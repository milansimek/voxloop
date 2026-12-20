//! Desktop hotkey and window configuration validation, defaults, and JSON persistence.

use crate::hotkey::{ParsePttKeyError, PttKey};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::path::Path;
use std::str::FromStr;
use thiserror::Error;

/// Selectable Linux Push-to-Talk hotkey backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinuxHotkeyBackend {
    /// Direct `/dev/input/event*` listener (default; works across KDE Plasma 6 Wayland
    /// with true key-down / key-up hold detection on single keys like `RightAlt`).
    #[default]
    Evdev,
    /// D-Bus `org.freedesktop.portal.GlobalShortcuts` via `ashpd` (sandbox-friendly,
    /// user-configurable in KDE System Settings).
    Portal,
}

impl LinuxHotkeyBackend {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Evdev => "evdev",
            Self::Portal => "portal",
        }
    }
}

impl fmt::Display for LinuxHotkeyBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for LinuxHotkeyBackend {
    type Err = ConfigError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "evdev" => Ok(Self::Evdev),
            "portal" => Ok(Self::Portal),
            other => Err(ConfigError::UnsupportedBackend(other.to_string())),
        }
    }
}

/// Selectable desktop window presentation mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowMode {
    /// Frameless always-on-top tray popover anchored bottom-right (default).
    #[default]
    Popover,
    /// Standard decorated, resizable window movable across monitors.
    Floating,
}

impl WindowMode {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Popover => "popover",
            Self::Floating => "floating",
        }
    }
}

impl fmt::Display for WindowMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for WindowMode {
    type Err = ConfigError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "popover" => Ok(Self::Popover),
            "floating" => Ok(Self::Floating),
            other => Err(ConfigError::UnsupportedWindowMode(other.to_string())),
        }
    }
}

/// Default logical width (px) for the roomier Floating window mode
/// (wide enough for the >= 820px two-column Settings layout with its left navigation rail).
pub const DEFAULT_FLOATING_WIDTH: u32 = 960;
/// Default logical height (px) for the roomier Floating window mode.
pub const DEFAULT_FLOATING_HEIGHT: u32 = 740;
/// Minimum logical width (px) for the resizable Floating window.
pub const MIN_FLOATING_WIDTH: u32 = 340;
/// Minimum logical height (px) for the resizable Floating window.
pub const MIN_FLOATING_HEIGHT: u32 = 460;
/// Horizontal margin (logical px) reserved when clamping the default floating width to a monitor.
const FLOATING_CLAMP_MARGIN_X: u32 = 40;
/// Vertical margin (logical px) reserved when clamping the default floating height to a monitor.
const FLOATING_CLAMP_MARGIN_Y: u32 = 60;
/// Horizontal margin (logical px) reserved when clamping a zoom-scaled popover width to a monitor.
const POPOVER_CLAMP_MARGIN_X: u32 = 32;
/// Vertical margin (logical px) reserved when clamping a zoom-scaled popover height to a monitor.
const POPOVER_CLAMP_MARGIN_Y: u32 = 72;

/// Compute the default logical `(width, height)` for `WindowMode::Floating` scaled by `ui_zoom`,
/// clamped cleanly against the current monitor's logical work area `(work_w, work_h)`
/// so it never overflows smaller laptop screens.
pub fn clamped_floating_size(monitor_logical: Option<(u32, u32)>, ui_zoom: f64) -> (u32, u32) {
    let zoom = clamp_ui_zoom(ui_zoom);
    let desired_w = ((DEFAULT_FLOATING_WIDTH as f64) * zoom).round() as u32;
    let desired_h = ((DEFAULT_FLOATING_HEIGHT as f64) * zoom).round() as u32;
    let Some((work_w, work_h)) = monitor_logical.filter(|&(w, h)| w > 0 && h > 0) else {
        return (desired_w, desired_h);
    };
    let max_w = work_w
        .saturating_sub(FLOATING_CLAMP_MARGIN_X)
        .max(MIN_FLOATING_WIDTH.min(work_w))
        .min(work_w);
    let max_h = work_h
        .saturating_sub(FLOATING_CLAMP_MARGIN_Y)
        .max(MIN_FLOATING_HEIGHT.min(work_h))
        .min(work_h);
    (desired_w.min(max_w), desired_h.min(max_h))
}

/// Selectable desktop popover window size preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PopoverSize {
    /// Compact popover (378 x 560 logical px).
    Small,
    /// Balanced default popover (430 x 660 logical px).
    #[default]
    Medium,
    /// Spacious popover (500 x 760 logical px).
    Large,
}

impl PopoverSize {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
        }
    }

    pub const fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Small => (378, 560),
            Self::Medium => (430, 660),
            Self::Large => (500, 760),
        }
    }

    /// Compute popover logical `(width, height)` scaled by `clamp_ui_zoom(ui_zoom)` and
    /// clamped cleanly against `monitor_logical` so the popover never overflows the screen.
    pub fn scaled_dimensions(
        self,
        ui_zoom: f64,
        monitor_logical: Option<(u32, u32)>,
    ) -> (u32, u32) {
        let zoom = clamp_ui_zoom(ui_zoom);
        let (base_w, base_h) = self.dimensions();
        let scaled_w = ((base_w as f64) * zoom).round() as u32;
        let scaled_h = ((base_h as f64) * zoom).round() as u32;
        let Some((work_w, work_h)) = monitor_logical.filter(|&(w, h)| w > 0 && h > 0) else {
            return (scaled_w, scaled_h);
        };
        let max_w = work_w
            .saturating_sub(POPOVER_CLAMP_MARGIN_X)
            .max(MIN_FLOATING_WIDTH.min(work_w))
            .min(work_w);
        let max_h = work_h
            .saturating_sub(POPOVER_CLAMP_MARGIN_Y)
            .max(MIN_FLOATING_HEIGHT.min(work_h))
            .min(work_h);
        (scaled_w.min(max_w), scaled_h.min(max_h))
    }
}

impl fmt::Display for PopoverSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for PopoverSize {
    type Err = ConfigError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "small" => Ok(Self::Small),
            "medium" => Ok(Self::Medium),
            "large" => Ok(Self::Large),
            other => Err(ConfigError::UnsupportedPopoverSize(other.to_string())),
        }
    }
}

/// Selectable Push-to-Talk recording indicator presentation when the main window is hidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordingIndicatorMode {
    /// Open the full VoxLoop window during Push-to-Talk (default).
    #[default]
    Full,
    /// Lightweight compact floating HUD card (372 x 154 logical px).
    Compact,
    /// Minimal floating recording status thin bar (244 x 44 logical px).
    Pill,
}

impl RecordingIndicatorMode {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Compact => "compact",
            Self::Pill => "pill",
        }
    }

    /// Logical `(width, height)` for the secondary `"recording-hud"` overlay window,
    /// or `None` when using the full main window.
    pub const fn overlay_dimensions(self) -> Option<(u32, u32)> {
        match self {
            Self::Full => None,
            Self::Compact => Some((372, 154)),
            Self::Pill => Some((244, 44)),
        }
    }
}

impl fmt::Display for RecordingIndicatorMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for RecordingIndicatorMode {
    type Err = ConfigError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "full" => Ok(Self::Full),
            "compact" => Ok(Self::Compact),
            "pill" => Ok(Self::Pill),
            other => Err(ConfigError::UnsupportedRecordingIndicator(other.to_string())),
        }
    }
}

/// Default WebView UI zoom factor (`1.0` = 100%).
pub const DEFAULT_UI_ZOOM: f64 = 1.0;
/// Minimum supported WebView UI zoom factor (`0.80` = 80%).
pub const MIN_UI_ZOOM: f64 = 0.80;
/// Maximum supported WebView UI zoom factor (`1.60` = 160%).
pub const MAX_UI_ZOOM: f64 = 1.60;
/// Incremental WebView UI zoom step (`0.10` = 10%).
pub const UI_ZOOM_STEP: f64 = 0.10;

const fn default_ui_zoom() -> f64 {
    DEFAULT_UI_ZOOM
}

const fn default_remote_window_control() -> bool {
    true
}

/// Clamp and normalize a WebView zoom factor to `MIN_UI_ZOOM..=MAX_UI_ZOOM`,
/// rounding cleanly to the nearest `0.05` (2 decimals) and falling back to
/// `DEFAULT_UI_ZOOM` for non-finite inputs.
pub fn clamp_ui_zoom(zoom: f64) -> f64 {
    if !zoom.is_finite() {
        return DEFAULT_UI_ZOOM;
    }
    let clamped = zoom.clamp(MIN_UI_ZOOM, MAX_UI_ZOOM);
    let stepped = (clamped * 20.0).round() / 20.0;
    ((stepped * 100.0).round() / 100.0).clamp(MIN_UI_ZOOM, MAX_UI_ZOOM)
}

/// Persisted desktop window and recording overlay configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesktopConfig {
    #[serde(default)]
    pub mode: WindowMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub popover_monitor: Option<String>,
    #[serde(default)]
    pub popover_size: PopoverSize,
    #[serde(default)]
    pub recording_indicator: RecordingIndicatorMode,
    #[serde(default = "default_ui_zoom")]
    pub ui_zoom: f64,
    #[serde(default = "default_remote_window_control")]
    pub remote_window_control: bool,
}

impl Default for DesktopConfig {
    fn default() -> Self {
        Self {
            mode: WindowMode::default(),
            popover_monitor: None,
            popover_size: PopoverSize::default(),
            recording_indicator: RecordingIndicatorMode::default(),
            ui_zoom: DEFAULT_UI_ZOOM,
            remote_window_control: true,
        }
    }
}

impl DesktopConfig {
    /// Load a persisted desktop config from disk, returning `Ok(None)` if the file does not exist.
    pub fn load_from_path(path: &Path) -> Result<Option<Self>, ConfigError> {
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(path)?;
        let mut cfg: Self = serde_json::from_str(&raw)?;
        cfg.ui_zoom = clamp_ui_zoom(cfg.ui_zoom);
        Ok(Some(cfg))
    }

    /// Persist the desktop config to disk as formatted JSON, creating parent directories if needed.
    pub fn save_to_path(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        fs::write(path, json)?;
        Ok(())
    }
}

/// Errors produced when validating or persisting desktop configs.
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("unsupported hotkey backend: {0} (expected 'evdev' or 'portal')")]
    UnsupportedBackend(String),
    #[error("unsupported window mode: {0} (expected 'popover' or 'floating')")]
    UnsupportedWindowMode(String),
    #[error("unsupported popover size: {0} (expected 'small', 'medium', or 'large')")]
    UnsupportedPopoverSize(String),
    #[error("unsupported recording indicator mode: {0} (expected 'full', 'compact', or 'pill')")]
    UnsupportedRecordingIndicator(String),
    #[error(transparent)]
    InvalidKey(#[from] ParsePttKeyError),
    #[error("key '{0}' cannot be used with the Linux evdev backend (choose RightAlt, RightCtrl, Pause, F13, or F8)")]
    IncompatibleEvdevKey(PttKey),
    #[error("key '{0}' cannot be registered as a macOS global hotkey (choose Ctrl+Shift+Space, F8, or F13)")]
    IncompatibleMacosKey(PttKey),
    #[error("failed to read/write config file: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to parse config JSON: {0}")]
    Json(#[from] serde_json::Error),
}

/// Persisted Push-to-Talk desktop hotkey configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyConfig {
    #[serde(default)]
    pub backend: LinuxHotkeyBackend,
    pub key: PttKey,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self::default_for_linux()
    }
}

impl HotkeyConfig {
    /// Default Linux configuration (`evdev` + `RightAlt`).
    pub const fn default_for_linux() -> Self {
        Self {
            backend: LinuxHotkeyBackend::Evdev,
            key: PttKey::RightAlt,
        }
    }

    /// Default Windows configuration (`RightAlt` single-key hold-to-talk via `WH_KEYBOARD_LL`).
    pub const fn default_for_windows() -> Self {
        Self {
            backend: LinuxHotkeyBackend::Evdev,
            key: PttKey::RightAlt,
        }
    }

    /// Default macOS configuration (`CommandOrControl+Shift+Space` via `CtrlShiftSpace`).
    pub const fn default_for_macos() -> Self {
        Self {
            backend: LinuxHotkeyBackend::Evdev,
            key: PttKey::CtrlShiftSpace,
        }
    }

    /// Platform-appropriate default configuration.
    pub const fn default_for_current_os() -> Self {
        #[cfg(target_os = "windows")]
        {
            Self::default_for_windows()
        }
        #[cfg(target_os = "macos")]
        {
            Self::default_for_macos()
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            Self::default_for_linux()
        }
    }

    /// Parse backend + key strings sent by the frontend `set_ptt_config` command.
    pub fn parse(backend: &str, key: &str) -> Result<Self, ConfigError> {
        let backend = LinuxHotkeyBackend::from_str(backend)?;
        let key = PttKey::from_str(key)?;
        Ok(Self { backend, key })
    }

    /// Validate that this config is usable on Linux.
    pub fn validate_linux(&self) -> Result<(), ConfigError> {
        if self.backend == LinuxHotkeyBackend::Evdev && self.key.evdev_key_code().is_none() {
            return Err(ConfigError::IncompatibleEvdevKey(self.key));
        }
        Ok(())
    }

    /// Validate that this config is usable on Windows.
    ///
    /// All `PttKey` variants are supported: single keys use `WH_KEYBOARD_LL`, and
    /// `Ctrl+Shift+Space` uses `tauri-plugin-global-shortcut`.
    pub fn validate_windows(&self) -> Result<(), ConfigError> {
        Ok(())
    }

    /// Validate that this config is usable on macOS.
    pub fn validate_macos(&self) -> Result<(), ConfigError> {
        if self.key.macos_shortcut().is_none() {
            return Err(ConfigError::IncompatibleMacosKey(self.key));
        }
        Ok(())
    }

    /// Validate for the current build target OS.
    pub fn validate_for_current_os(&self) -> Result<(), ConfigError> {
        #[cfg(target_os = "windows")]
        {
            self.validate_windows()
        }
        #[cfg(target_os = "macos")]
        {
            self.validate_macos()
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            self.validate_linux()
        }
    }

    /// Load a persisted config from disk, returning `Ok(None)` if the file does not exist.
    pub fn load_from_path(path: &Path) -> Result<Option<Self>, ConfigError> {
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(path)?;
        let cfg: Self = serde_json::from_str(&raw)?;
        Ok(Some(cfg))
    }

    /// Persist the config to disk as formatted JSON, creating parent directories if needed.
    pub fn save_to_path(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        fs::write(path, json)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_evdev_right_alt_on_linux() {
        let cfg = HotkeyConfig::default();
        assert_eq!(cfg.backend, LinuxHotkeyBackend::Evdev);
        assert_eq!(cfg.key, PttKey::RightAlt);
        assert!(cfg.validate_linux().is_ok());
    }

    #[test]
    fn validates_linux_evdev_and_portal_combinations() {
        let evdev_ok = HotkeyConfig::parse("evdev", "F13").unwrap();
        assert!(evdev_ok.validate_linux().is_ok());

        let evdev_chord = HotkeyConfig::parse("evdev", "Ctrl+Shift+Space").unwrap();
        assert!(matches!(
            evdev_chord.validate_linux(),
            Err(ConfigError::IncompatibleEvdevKey(PttKey::CtrlShiftSpace))
        ));

        let portal_chord = HotkeyConfig::parse("portal", "Ctrl+Shift+Space").unwrap();
        assert!(portal_chord.validate_linux().is_ok());
    }

    #[test]
    fn validates_windows_and_macos_combinations() {
        let win_default = HotkeyConfig::default_for_windows();
        assert_eq!(win_default.key, PttKey::RightAlt);
        assert!(win_default.validate_windows().is_ok());

        for key in [
            "RightAlt",
            "RightCtrl",
            "RightShift",
            "Pause",
            "F13",
            "F8",
            "Ctrl+Shift+Space",
        ] {
            let cfg = HotkeyConfig::parse("evdev", key).unwrap();
            assert!(
                cfg.validate_windows().is_ok(),
                "Windows should accept {key}"
            );
        }

        let mac_default = HotkeyConfig::default_for_macos();
        assert!(mac_default.validate_macos().is_ok());
        assert!(HotkeyConfig::parse("evdev", "F13").unwrap().validate_macos().is_ok());
        assert!(matches!(
            HotkeyConfig::parse("evdev", "RightAlt").unwrap().validate_macos(),
            Err(ConfigError::IncompatibleMacosKey(PttKey::RightAlt))
        ));
        assert!(matches!(
            HotkeyConfig::parse("evdev", "Pause").unwrap().validate_macos(),
            Err(ConfigError::IncompatibleMacosKey(PttKey::Pause))
        ));
    }

    #[test]
    fn rejects_unknown_backend_and_key() {
        assert!(matches!(
            HotkeyConfig::parse("x11", "RightAlt"),
            Err(ConfigError::UnsupportedBackend(_))
        ));
        assert!(matches!(
            HotkeyConfig::parse("evdev", "AltGr"),
            Err(ConfigError::InvalidKey(_))
        ));
    }

    #[test]
    fn serializes_and_persists_roundtrip() {
        let cfg = HotkeyConfig {
            backend: LinuxHotkeyBackend::Portal,
            key: PttKey::CtrlShiftSpace,
        };
        let json = serde_json::to_string(&cfg).unwrap();
        assert_eq!(json, r#"{"backend":"portal","key":"Ctrl+Shift+Space"}"#);
        let back: HotkeyConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, cfg);

        let dir = std::env::temp_dir().join(format!(
            "voxloop-desktop-core-test-{}",
            std::process::id()
        ));
        let path = dir.join("hotkey.json");
        cfg.save_to_path(&path).unwrap();
        let loaded = HotkeyConfig::load_from_path(&path).unwrap().unwrap();
        assert_eq!(loaded, cfg);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn window_mode_defaults_parses_and_formats() {
        assert_eq!(WindowMode::default(), WindowMode::Popover);
        assert_eq!(WindowMode::Popover.as_str(), "popover");
        assert_eq!(WindowMode::Floating.as_str(), "floating");
        assert_eq!(WindowMode::Floating.to_string(), "floating");

        assert_eq!(WindowMode::from_str("popover").unwrap(), WindowMode::Popover);
        assert_eq!(WindowMode::from_str(" Floating ").unwrap(), WindowMode::Floating);
        assert!(matches!(
            WindowMode::from_str("docked"),
            Err(ConfigError::UnsupportedWindowMode(_))
        ));
    }

    #[test]
    fn popover_size_defaults_parses_and_dimensions() {
        assert_eq!(PopoverSize::default(), PopoverSize::Medium);
        assert_eq!(PopoverSize::Small.dimensions(), (378, 560));
        assert_eq!(PopoverSize::Medium.dimensions(), (430, 660));
        assert_eq!(PopoverSize::Large.dimensions(), (500, 760));

        assert_eq!(PopoverSize::Small.as_str(), "small");
        assert_eq!(PopoverSize::Medium.to_string(), "medium");
        assert_eq!(PopoverSize::Large.as_str(), "large");

        assert_eq!(PopoverSize::from_str("small").unwrap(), PopoverSize::Small);
        assert_eq!(PopoverSize::from_str(" Medium ").unwrap(), PopoverSize::Medium);
        assert_eq!(PopoverSize::from_str("LARGE").unwrap(), PopoverSize::Large);
        assert!(matches!(
            PopoverSize::from_str("xl"),
            Err(ConfigError::UnsupportedPopoverSize(_))
        ));
    }

    #[test]
    fn popover_size_scaled_dimensions_and_monitor_clamping() {
        // Exact scaling across zoom levels on an unconstrained / large display.
        assert_eq!(PopoverSize::Small.scaled_dimensions(0.8, None), (302, 448));
        assert_eq!(PopoverSize::Medium.scaled_dimensions(1.0, None), (430, 660));
        assert_eq!(PopoverSize::Large.scaled_dimensions(1.2, None), (600, 912));
        assert_eq!(PopoverSize::Large.scaled_dimensions(1.6, None), (800, 1216));

        // Large 2560x1440 monitor keeps full scaled dimensions up to 1.6x.
        assert_eq!(
            PopoverSize::Large.scaled_dimensions(1.2, Some((2560, 1440))),
            (600, 912)
        );
        assert_eq!(
            PopoverSize::Large.scaled_dimensions(1.6, Some((2560, 1440))),
            (800, 1216)
        );

        // Out-of-range and non-finite zooms are normalized via clamp_ui_zoom.
        assert_eq!(
            PopoverSize::Medium.scaled_dimensions(f64::NAN, Some((2560, 1440))),
            (430, 660)
        );
        assert_eq!(
            PopoverSize::Small.scaled_dimensions(0.1, Some((2560, 1440))),
            (302, 448)
        );
        assert_eq!(
            PopoverSize::Large.scaled_dimensions(3.0, Some((2560, 1440))),
            (800, 1216)
        );

        // Small laptop monitor clamps height/width cleanly without overflowing the work area.
        assert_eq!(
            PopoverSize::Large.scaled_dimensions(1.2, Some((1366, 768))),
            (600, 696)
        );
        assert_eq!(
            PopoverSize::Large.scaled_dimensions(1.6, Some((1280, 720))),
            (800, 648)
        );
        assert_eq!(
            PopoverSize::Large.scaled_dimensions(1.6, Some((600, 500))),
            (568, 460)
        );
        assert_eq!(
            PopoverSize::Medium.scaled_dimensions(1.0, Some((300, 400))),
            (300, 400)
        );
    }

    #[test]
    fn clamped_floating_size_respects_defaults_zoom_and_small_monitors() {
        // Unknown or zero monitor dimensions return the scaled 960x740 default.
        assert_eq!(clamped_floating_size(None, 1.0), (960, 740));
        assert_eq!(clamped_floating_size(Some((0, 0)), 1.0), (960, 740));
        assert_eq!(clamped_floating_size(Some((1920, 0)), 1.0), (960, 740));

        // Standard desktop monitors keep the full zoom-scaled floating size.
        assert_eq!(clamped_floating_size(Some((2560, 1440)), 1.0), (960, 740));
        assert_eq!(clamped_floating_size(Some((2560, 1440)), 1.2), (1152, 888));
        assert_eq!(clamped_floating_size(Some((2560, 1440)), 1.6), (1536, 1184));
        assert_eq!(clamped_floating_size(Some((1920, 1080)), 1.0), (960, 740));
        assert_eq!(clamped_floating_size(Some((1920, 1080)), 1.2), (1152, 888));
        assert_eq!(clamped_floating_size(Some((1920, 1080)), 1.6), (1536, 1020));

        // Compact laptop displays clamp cleanly with margins for panels.
        assert_eq!(clamped_floating_size(Some((1366, 768)), 1.0), (960, 708));
        assert_eq!(clamped_floating_size(Some((1280, 720)), 1.2), (1152, 660));
        assert_eq!(clamped_floating_size(Some((1280, 720)), 1.6), (1240, 660));

        // Narrow/short displays clamp both axes without exceeding the screen.
        assert_eq!(clamped_floating_size(Some((480, 540)), 1.0), (440, 480));
        assert_eq!(clamped_floating_size(Some((360, 480)), 1.0), (340, 460));
        assert_eq!(clamped_floating_size(Some((300, 400)), 1.0), (300, 400));
    }

    #[test]
    fn recording_indicator_mode_defaults_parses_and_dimensions() {
        assert_eq!(RecordingIndicatorMode::default(), RecordingIndicatorMode::Full);
        assert_eq!(RecordingIndicatorMode::Full.overlay_dimensions(), None);
        assert_eq!(RecordingIndicatorMode::Compact.overlay_dimensions(), Some((372, 154)));
        assert_eq!(RecordingIndicatorMode::Pill.overlay_dimensions(), Some((244, 44)));

        assert_eq!(RecordingIndicatorMode::Full.as_str(), "full");
        assert_eq!(RecordingIndicatorMode::Compact.to_string(), "compact");
        assert_eq!(RecordingIndicatorMode::Pill.as_str(), "pill");

        assert_eq!(
            RecordingIndicatorMode::from_str("full").unwrap(),
            RecordingIndicatorMode::Full
        );
        assert_eq!(
            RecordingIndicatorMode::from_str(" Compact ").unwrap(),
            RecordingIndicatorMode::Compact
        );
        assert_eq!(
            RecordingIndicatorMode::from_str("PILL").unwrap(),
            RecordingIndicatorMode::Pill
        );
        assert!(matches!(
            RecordingIndicatorMode::from_str("banner"),
            Err(ConfigError::UnsupportedRecordingIndicator(_))
        ));
    }

    #[test]
    fn clamp_ui_zoom_normalizes_bounds_steps_and_non_finite_values() {
        assert_eq!(clamp_ui_zoom(1.0), 1.0);
        assert_eq!(clamp_ui_zoom(0.80), 0.80);
        assert_eq!(clamp_ui_zoom(1.60), 1.60);

        // Clamps out-of-range values
        assert_eq!(clamp_ui_zoom(0.10), MIN_UI_ZOOM);
        assert_eq!(clamp_ui_zoom(-2.5), MIN_UI_ZOOM);
        assert_eq!(clamp_ui_zoom(2.25), MAX_UI_ZOOM);

        // Non-finite inputs fall back to default 1.0
        assert_eq!(clamp_ui_zoom(f64::NAN), DEFAULT_UI_ZOOM);
        assert_eq!(clamp_ui_zoom(f64::INFINITY), DEFAULT_UI_ZOOM);
        assert_eq!(clamp_ui_zoom(f64::NEG_INFINITY), DEFAULT_UI_ZOOM);

        // Eliminates floating-point drift and rounds cleanly to nearest 0.05
        assert_eq!(clamp_ui_zoom(1.0 + UI_ZOOM_STEP), 1.1);
        assert_eq!(clamp_ui_zoom(1.1 + UI_ZOOM_STEP), 1.2);
        assert_eq!(clamp_ui_zoom(1.2 - UI_ZOOM_STEP), 1.1);
        assert_eq!(clamp_ui_zoom(1.03), 1.05);
        assert_eq!(clamp_ui_zoom(1.02), 1.0);
        assert_eq!(clamp_ui_zoom(0.95), 0.95);
    }

    #[test]
    fn desktop_config_serializes_and_persists_roundtrip() {
        assert_eq!(DesktopConfig::default().ui_zoom, DEFAULT_UI_ZOOM);

        // Omitted optional fields default cleanly when loading minimal JSON
        let minimal: DesktopConfig = serde_json::from_str(r#"{"mode":"floating"}"#).unwrap();
        assert_eq!(
            minimal,
            DesktopConfig {
                mode: WindowMode::Floating,
                popover_monitor: None,
                popover_size: PopoverSize::Medium,
                recording_indicator: RecordingIndicatorMode::Full,
                ui_zoom: DEFAULT_UI_ZOOM,
                remote_window_control: true,
            }
        );
        let minimal_json = serde_json::to_string(&minimal).unwrap();
        assert_eq!(
            minimal_json,
            r#"{"mode":"floating","popover_size":"medium","recording_indicator":"full","ui_zoom":1.0,"remote_window_control":true}"#
        );

        // Full config with popover_monitor + popover_size + recording_indicator + ui_zoom roundtrips
        let cfg = DesktopConfig {
            mode: WindowMode::Popover,
            popover_monitor: Some("DP-2".to_string()),
            popover_size: PopoverSize::Large,
            recording_indicator: RecordingIndicatorMode::Compact,
            ui_zoom: 1.2,
            remote_window_control: false,
        };
        let json = serde_json::to_string(&cfg).unwrap();
        assert_eq!(
            json,
            r#"{"mode":"popover","popover_monitor":"DP-2","popover_size":"large","recording_indicator":"compact","ui_zoom":1.2,"remote_window_control":false}"#
        );
        let back: DesktopConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, cfg);

        let dir = std::env::temp_dir().join(format!(
            "voxloop-desktop-core-window-test-{}",
            std::process::id()
        ));
        let path = dir.join("window.json");
        let _ = fs::remove_file(&path);
        assert_eq!(DesktopConfig::load_from_path(&path).unwrap(), None);

        cfg.save_to_path(&path).unwrap();
        let loaded = DesktopConfig::load_from_path(&path).unwrap().unwrap();
        assert_eq!(loaded, cfg);

        // Out-of-range persisted zoom is clamped cleanly on load
        fs::write(&path, r#"{"mode":"popover","ui_zoom":3.5}"#).unwrap();
        let clamped_loaded = DesktopConfig::load_from_path(&path).unwrap().unwrap();
        assert_eq!(clamped_loaded.ui_zoom, MAX_UI_ZOOM);

        let _ = fs::remove_dir_all(&dir);
    }
}
