use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;

/// API prefix shared by the server, CLI, desktop wrapper, and PWA frontend.
pub const API_PREFIX: &str = "/api/v1/voice";

/// Default auto-send countdown duration in seconds after speech-to-text completes.
pub const DEFAULT_PREVIEW_SECS: u32 = 5;

/// Maximum number of clickable link buttons allowed on a single voice message.
pub const MAX_MESSAGE_LINKS: usize = 8;

/// Maximum number of attachments allowed on a single message, dispatch, or reply.
pub const MAX_MESSAGE_ATTACHMENTS: usize = 4;

/// Maximum character length of a message link button label.
pub const MAX_MESSAGE_LINK_LABEL_CHARS: usize = 80;

/// Maximum character length of a validated HTTP(S) URL.
pub const MAX_HTTP_URL_CHARS: usize = 4096;

/// Default cosine similarity threshold for speaker verification.
pub const DEFAULT_SPEAKER_THRESHOLD: f32 = 0.52;

/// Minimum allowed cosine similarity threshold for speaker verification.
pub const MIN_SPEAKER_THRESHOLD: f32 = 0.25;

/// Maximum allowed cosine similarity threshold for speaker verification.
pub const MAX_SPEAKER_THRESHOLD: f32 = 0.85;

/// Maximum number of custom STT dictionary entries allowed.
pub const MAX_DICTIONARY_ENTRIES: usize = 200;

/// Maximum character length of a custom dictionary `from` phrase.
pub const MAX_DICTIONARY_FROM_CHARS: usize = 80;

/// Maximum character length of a custom dictionary `to` replacement.
pub const MAX_DICTIONARY_TO_CHARS: usize = 120;

/// Minimum supported TTS speaking speed multiplier.
pub const MIN_TTS_SPEED: f32 = 0.75;

/// Maximum supported TTS speaking speed multiplier.
pub const MAX_TTS_SPEED: f32 = 1.50;

/// Supported remote browser control actions for TV / browser companion clients.
pub const SUPPORTED_BROWSER_ACTIONS: &[&str] = &[
    "scroll_down",
    "scroll_up",
    "scroll_top",
    "scroll_bottom",
    "zoom_in",
    "zoom_out",
    "zoom_reset",
    "zoom_set",
    "back",
    "forward",
    "reload",
    "click",
    "home",
    "pointer_move",
    "pointer_click",
    "scroll_by",
    "input_text",
    "display_mode",
];

/// Supported GPU contrast/range display presets for the `display_mode` browser action.
pub const SUPPORTED_DISPLAY_MODES: &[&str] = &[
    "standard",
    "tv_range",
    "soft",
    "vivid",
    "custom",
    "cycle",
];

/// Minimum allowed contrast multiplier for [`TvPictureSettings`].
pub const TV_PICTURE_MIN_CONTRAST: f32 = 0.50;
/// Maximum allowed contrast multiplier for [`TvPictureSettings`].
pub const TV_PICTURE_MAX_CONTRAST: f32 = 1.50;
/// Minimum allowed brightness offset for [`TvPictureSettings`].
pub const TV_PICTURE_MIN_BRIGHTNESS: f32 = -60.0;
/// Maximum allowed brightness offset for [`TvPictureSettings`].
pub const TV_PICTURE_MAX_BRIGHTNESS: f32 = 60.0;
/// Minimum allowed saturation multiplier for [`TvPictureSettings`].
pub const TV_PICTURE_MIN_SATURATION: f32 = 0.00;
/// Maximum allowed saturation multiplier for [`TvPictureSettings`].
pub const TV_PICTURE_MAX_SATURATION: f32 = 1.60;
/// Minimum allowed warmth offset for [`TvPictureSettings`].
pub const TV_PICTURE_MIN_WARMTH: f32 = -50.0;
/// Maximum allowed warmth offset for [`TvPictureSettings`].
pub const TV_PICTURE_MAX_WARMTH: f32 = 50.0;
/// Minimum allowed black level floor (0..255 scale) for [`TvPictureSettings`].
pub const TV_PICTURE_MIN_BLACK_LEVEL: f32 = 0.0;
/// Maximum allowed black level floor (0..255 scale) for [`TvPictureSettings`].
pub const TV_PICTURE_MAX_BLACK_LEVEL: f32 = 40.0;
/// Minimum allowed white level ceiling (0..255 scale) for [`TvPictureSettings`].
pub const TV_PICTURE_MIN_WHITE_LEVEL: f32 = 200.0;
/// Maximum allowed white level ceiling (0..255 scale) for [`TvPictureSettings`].
pub const TV_PICTURE_MAX_WHITE_LEVEL: f32 = 255.0;

/// Minimum allowed scroll viewport fraction for `BrowserActionRequest::amount`.
pub const BROWSER_ACTION_MIN_AMOUNT: f32 = 0.05;

/// Maximum allowed scroll viewport fraction for `BrowserActionRequest::amount`.
pub const BROWSER_ACTION_MAX_AMOUNT: f32 = 5.0;

/// Minimum allowed zoom percentage for `BrowserActionRequest::zoom_percent`.
pub const BROWSER_ACTION_MIN_ZOOM_PERCENT: u16 = 50;

/// Maximum allowed zoom percentage for `BrowserActionRequest::zoom_percent`.
pub const BROWSER_ACTION_MAX_ZOOM_PERCENT: u16 = 300;

/// Maximum absolute normalized viewport delta for `pointer_move` (`-2.0..=2.0`).
pub const BROWSER_ACTION_MAX_POINTER_DELTA: f32 = 2.0;

/// Maximum absolute normalized viewport delta for `scroll_by` (`-5.0..=5.0`).
pub const BROWSER_ACTION_MAX_SCROLL_DELTA: f32 = 5.0;

/// Validate and normalize a browser action string to its canonical lowercase identifier.
pub fn normalize_browser_action(raw: &str) -> Option<&'static str> {
    let lower = raw.trim().to_ascii_lowercase();
    SUPPORTED_BROWSER_ACTIONS
        .iter()
        .copied()
        .find(|&action| action == lower)
}

/// Supported remote desktop window control actions.
pub const SUPPORTED_WINDOW_ACTIONS: &[&str] = &[
    "minimize_all",
    "restore_all",
    "focus",
    "minimize",
    "maximize",
    "close",
    "list",
    "list_monitors",
    "launch",
    "screenshot",
];

/// Maximum allowed character length for a window control query or application target.
pub const MAX_WINDOW_QUERY_CHARS: usize = 256;

/// Default timeout (ms) to wait for a desktop client to reply with a window action result.
pub const DEFAULT_WINDOW_ACTION_WAIT_MS: u64 = 5_000;

/// Default timeout (ms) to wait for a desktop screenshot capture and upload result.
pub const DEFAULT_WINDOW_SCREENSHOT_WAIT_MS: u64 = 10_000;

/// Minimum clamped timeout (ms) for waiting on a window action result.
pub const MIN_WINDOW_ACTION_WAIT_MS: u64 = 500;

/// Maximum clamped timeout (ms) for waiting on a window action result.
pub const MAX_WINDOW_ACTION_WAIT_MS: u64 = 15_000;

/// Validate and normalize a desktop window action string to its canonical lowercase identifier.
pub fn normalize_window_action(raw: &str) -> Option<&'static str> {
    let lower = raw.trim().to_ascii_lowercase();
    SUPPORTED_WINDOW_ACTIONS
        .iter()
        .copied()
        .find(|&action| action == lower)
}

/// Returns `true` when the normalized desktop window action requires a non-empty `query`.
pub fn window_action_requires_query(action: &str) -> bool {
    matches!(
        action,
        "focus" | "minimize" | "maximize" | "close" | "launch"
    )
}

/// Valid sentence-pause preset values for TTS synthesis.
pub const TTS_PAUSE_PRESETS: &[&str] = &["off", "brisk", "balanced", "studio"];

/// Default sentence-pause preset when unset in server settings.
pub const DEFAULT_TTS_PAUSE_PRESET: &str = "off";

/// Default preferred voice provider policy when unset in server settings.
pub const DEFAULT_PREFERRED_VOICE_PROVIDER: &str = "all";

fn default_preferred_voice_provider() -> String {
    DEFAULT_PREFERRED_VOICE_PROVIDER.to_string()
}

/// Validate and normalize a TTS `pause_preset` value (`"off"`, `"brisk"`, `"balanced"`, `"studio"`).
pub fn normalize_pause_preset(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "off" => Some("off"),
        "brisk" => Some("brisk"),
        "balanced" => Some("balanced"),
        "studio" => Some("studio"),
        _ => None,
    }
}

/// Validate and normalize a `preferred_voice_provider` policy value
/// (`"all"`, `"google_chirp"` / `"google"`, or `"local"`).
pub fn normalize_preferred_voice_provider(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "all" => Some("all"),
        "google_chirp" | "google" => Some("google_chirp"),
        "local" => Some("local"),
        _ => None,
    }
}

/// Returns `true` when `voice_id` identifies a Google Cloud Chirp 3: HD voice
/// (any voice ID containing `"-Chirp3-HD-"` case-insensitively).
pub fn is_google_chirp_voice(voice_id: &str) -> bool {
    voice_id
        .trim()
        .to_ascii_lowercase()
        .contains("-chirp3-hd-")
}

/// Returns `true` when a TTS `provider` identifier (e.g. `"google_chirp"`,
/// `"openai_compat"`, `"local_kokoro"`, `"local"`) matches the preferred
/// voice provider policy (`"all"`, `"google_chirp"`, or `"local"`).
pub fn voice_matches_provider_preference(provider: &str, pref: &str) -> bool {
    match normalize_preferred_voice_provider(pref).unwrap_or(DEFAULT_PREFERRED_VOICE_PROVIDER) {
        "google_chirp" => provider.trim().eq_ignore_ascii_case("google_chirp"),
        "local" => !provider.trim().eq_ignore_ascii_case("google_chirp"),
        _ => true,
    }
}

/// Distinct English voices shipped in Kokoro-82M v1.0, assigned deterministically per agent peer.
pub const KOKORO_EN_VOICES: &[&str] = &[
    "af_heart",
    "bm_george",
    "am_michael",
    "bf_emma",
    "af_bella",
    "am_adam",
    "bf_isabella",
    "bm_lewis",
];

/// Phonetically distinct English names assigned deterministically to agent sessions
/// when friendly agent callsigns are enabled.
pub const FRIENDLY_AGENT_NAMES: &[&str] = &[
    "Alex", "Maya", "Liam", "Clara", "Owen", "Nora",
    "Sam", "Elena", "Marcus", "Grace", "Callum", "Ruby",
    "Noah", "Hannah", "Leo", "Tessa", "Isaac", "Chloe",
    "Victor", "Sophie", "Daniel", "Alice", "Henry", "Emma",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageMode {
    Ask,
    Notify,
}

impl MessageMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Notify => "notify",
        }
    }

    pub fn from_db(s: &str) -> Result<Self, CoreError> {
        match s {
            "ask" => Ok(Self::Ask),
            "notify" => Ok(Self::Notify),
            other => Err(CoreError::InvalidValue(format!("unknown mode: {other}"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageStatus {
    Waiting,
    Replied,
    Dismissed,
    Expired,
}

impl MessageStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Replied => "replied",
            Self::Dismissed => "dismissed",
            Self::Expired => "expired",
        }
    }

    pub fn from_db(s: &str) -> Result<Self, CoreError> {
        match s {
            "waiting" => Ok(Self::Waiting),
            "replied" => Ok(Self::Replied),
            "dismissed" => Ok(Self::Dismissed),
            "expired" => Ok(Self::Expired),
            other => Err(CoreError::InvalidValue(format!("unknown status: {other}"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReplyVia {
    Voice,
    Choice,
    Text,
}

impl ReplyVia {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Voice => "voice",
            Self::Choice => "choice",
            Self::Text => "text",
        }
    }

    pub fn from_db(s: &str) -> Result<Self, CoreError> {
        match s {
            "voice" => Ok(Self::Voice),
            "choice" => Ok(Self::Choice),
            "text" => Ok(Self::Text),
            other => Err(CoreError::InvalidValue(format!("unknown reply_via: {other}"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HarnessKind {
    Agy,
    Claude,
    Opencode,
    Hermes,
    Other,
}

impl HarnessKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Agy => "agy",
            Self::Claude => "claude",
            Self::Opencode => "opencode",
            Self::Hermes => "hermes",
            Self::Other => "other",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "agy" | "antigravity" => Self::Agy,
            "claude" | "claude-code" => Self::Claude,
            "opencode" => Self::Opencode,
            "hermes" => Self::Hermes,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionSource {
    Voxloop,
    AgentBus,
}

impl SessionSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Voxloop => "voxloop",
            Self::AgentBus => "agent-bus",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "agent-bus" => Self::AgentBus,
            _ => Self::Voxloop,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutableSession {
    pub id: String,
    pub peer: String,
    pub harness: HarnessKind,
    pub host: String,
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    pub source: SessionSource,
    pub listening: bool,
    pub last_seen_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_interaction_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_voice_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_voice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_style_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterSessionRequest {
    pub peer: String,
    pub harness: HarnessKind,
    pub host: String,
    pub project: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    #[serde(default)]
    pub listening: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchCandidate {
    pub session: RoutableSession,
    pub score: u32,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DispatchMatchRequest {
    pub transcript: String,
    #[serde(default)]
    pub active_notify_peer: Option<String>,
    #[serde(default)]
    pub active_notify_age_secs: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchMatchResponse {
    #[serde(default)]
    pub matched: Option<DispatchCandidate>,
    pub candidates: Vec<DispatchCandidate>,
    #[serde(default)]
    pub address_phrase: Option<String>,
    pub cleaned_body: String,
    #[serde(default)]
    pub explicit_address: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routed_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentRef {
    pub id: String,
    pub url: String,
    pub mime: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadAttachmentResponse {
    pub id: String,
    pub url: String,
    pub mime: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DispatchSendRequest {
    pub peer: String,
    pub source: SessionSource,
    pub text: String,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchSendResponse {
    pub id: String,
    pub peer: String,
    pub source: SessionSource,
    pub recipient_listening: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboundDispatch {
    pub id: String,
    pub peer: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_device: Option<String>,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<AttachmentRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchWaitResponse {
    pub peer: String,
    pub dispatches: Vec<InboundDispatch>,
    pub timed_out: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_voice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_style_hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentDispatchItem {
    pub id: String,
    pub peer: String,
    pub source: SessionSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_device: Option<String>,
    pub delivered: bool,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<AttachmentRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageLink {
    pub label: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenUrlRequest {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_peer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenUrlEvent {
    pub id: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_peer: Option<String>,
    pub target_device: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenUrlResponse {
    pub ok: bool,
    pub id: String,
    pub url: String,
    pub target_device: String,
    pub delivered_sse: bool,
    pub push_sent: usize,
}

/// Fine-grained TV display picture settings for the `display_mode` browser action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TvPictureSettings {
    pub contrast: f32,
    pub brightness: f32,
    pub saturation: f32,
    pub warmth: f32,
    pub black_level: f32,
    pub white_level: f32,
}

impl Default for TvPictureSettings {
    fn default() -> Self {
        Self {
            contrast: 1.00,
            brightness: 0.0,
            saturation: 1.00,
            warmth: 0.0,
            black_level: 0.0,
            white_level: 255.0,
        }
    }
}

impl TvPictureSettings {
    /// Return the canonical picture settings for a named display preset.
    pub fn for_preset(mode: &str) -> Option<Self> {
        match mode.trim().to_ascii_lowercase().as_str() {
            "standard" => Some(Self::default()),
            "tv_range" => Some(Self {
                contrast: 1.00,
                brightness: 0.0,
                saturation: 1.00,
                warmth: 0.0,
                black_level: 16.0,
                white_level: 235.0,
            }),
            "soft" => Some(Self {
                contrast: 0.88,
                brightness: 0.0,
                saturation: 0.92,
                warmth: 8.0,
                black_level: 18.0,
                white_level: 234.0,
            }),
            "vivid" => Some(Self {
                contrast: 1.12,
                brightness: 0.0,
                saturation: 1.18,
                warmth: 0.0,
                black_level: 0.0,
                white_level: 255.0,
            }),
            _ => None,
        }
    }

    /// Validate that all picture parameters are finite and within supported bounds.
    pub fn validate(&self) -> Result<(), CoreError> {
        let checks = [
            (
                "contrast",
                self.contrast,
                TV_PICTURE_MIN_CONTRAST,
                TV_PICTURE_MAX_CONTRAST,
            ),
            (
                "brightness",
                self.brightness,
                TV_PICTURE_MIN_BRIGHTNESS,
                TV_PICTURE_MAX_BRIGHTNESS,
            ),
            (
                "saturation",
                self.saturation,
                TV_PICTURE_MIN_SATURATION,
                TV_PICTURE_MAX_SATURATION,
            ),
            (
                "warmth",
                self.warmth,
                TV_PICTURE_MIN_WARMTH,
                TV_PICTURE_MAX_WARMTH,
            ),
            (
                "black_level",
                self.black_level,
                TV_PICTURE_MIN_BLACK_LEVEL,
                TV_PICTURE_MAX_BLACK_LEVEL,
            ),
            (
                "white_level",
                self.white_level,
                TV_PICTURE_MIN_WHITE_LEVEL,
                TV_PICTURE_MAX_WHITE_LEVEL,
            ),
        ];

        for (name, value, min, max) in checks {
            if !value.is_finite() || !(min..=max).contains(&value) {
                return Err(CoreError::InvalidValue(format!(
                    "picture.{name} must be finite and between {min} and {max}"
                )));
            }
        }

        if !(self.black_level < self.white_level) {
            return Err(CoreError::InvalidValue(
                "picture.black_level must be less than picture.white_level".to_string(),
            ));
        }

        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrowserActionRequest {
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom_percent: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dx: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dy: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submit: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<TvPictureSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_peer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrowserActionEvent {
    pub id: String,
    pub action: String,
    pub target_device: String,
    #[serde(default)]
    pub amount: Option<f32>,
    #[serde(default)]
    pub zoom_percent: Option<u16>,
    #[serde(default)]
    pub selector: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dx: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dy: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submit: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<TvPictureSettings>,
    #[serde(default)]
    pub from_peer: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserActionResponse {
    pub ok: bool,
    pub id: String,
    pub action: String,
    pub target_device: String,
    pub delivered_sse: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ValidatedBrowserAction {
    pub action: &'static str,
    pub amount: Option<f32>,
    pub zoom_percent: Option<u16>,
    pub selector: Option<String>,
    pub text: Option<String>,
    pub dx: Option<f32>,
    pub dy: Option<f32>,
    pub submit: Option<bool>,
    pub picture: Option<TvPictureSettings>,
    pub from_peer: Option<String>,
}

/// Validate and normalize a [`BrowserActionRequest`] against the remote browser action contract.
pub fn validate_browser_action_request(
    req: &BrowserActionRequest,
) -> Result<ValidatedBrowserAction, CoreError> {
    let action = normalize_browser_action(&req.action).ok_or_else(|| {
        CoreError::InvalidValue(format!(
            "unsupported browser action '{}'; expected one of: {}",
            req.action.trim(),
            SUPPORTED_BROWSER_ACTIONS.join(", ")
        ))
    })?;

    if let Some(amount) = req.amount
        && (!amount.is_finite()
            || !(BROWSER_ACTION_MIN_AMOUNT..=BROWSER_ACTION_MAX_AMOUNT).contains(&amount))
    {
        return Err(CoreError::InvalidValue(format!(
            "amount must be finite and between {BROWSER_ACTION_MIN_AMOUNT} and {BROWSER_ACTION_MAX_AMOUNT}"
        )));
    }

    if let Some(zoom_percent) = req.zoom_percent
        && !(BROWSER_ACTION_MIN_ZOOM_PERCENT..=BROWSER_ACTION_MAX_ZOOM_PERCENT)
            .contains(&zoom_percent)
    {
        return Err(CoreError::InvalidValue(format!(
            "zoom_percent must be between {BROWSER_ACTION_MIN_ZOOM_PERCENT} and {BROWSER_ACTION_MAX_ZOOM_PERCENT}"
        )));
    }

    if action == "zoom_set" && req.zoom_percent.is_none() {
        return Err(CoreError::InvalidValue(format!(
            "zoom_percent ({BROWSER_ACTION_MIN_ZOOM_PERCENT}..={BROWSER_ACTION_MAX_ZOOM_PERCENT}) is required when action is 'zoom_set'"
        )));
    }

    let selector = req
        .selector
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let text = req
        .text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let from_peer = req
        .from_peer
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if action == "click" && selector.is_none() && text.is_none() {
        return Err(CoreError::InvalidValue(
            "selector or text is required when action is 'click'".to_string(),
        ));
    }

    if action == "input_text" && text.is_none() {
        return Err(CoreError::InvalidValue(
            "non-empty text is required when action is 'input_text'".to_string(),
        ));
    }

    let (text, picture) = if action == "display_mode" {
        if let Some(ref pic) = req.picture {
            pic.validate()?;
            let mode = match text {
                None => Some("custom".to_string()),
                Some(raw) => {
                    let normalized = raw.to_ascii_lowercase();
                    if normalized == "cycle" {
                        return Err(CoreError::InvalidValue(
                            "display_mode 'cycle' cannot be combined with picture settings"
                                .to_string(),
                        ));
                    }
                    if SUPPORTED_DISPLAY_MODES.contains(&normalized.as_str()) {
                        Some(normalized)
                    } else {
                        return Err(CoreError::InvalidValue(format!(
                            "unsupported display_mode '{raw}'; expected one of: {}",
                            SUPPORTED_DISPLAY_MODES.join(", ")
                        )));
                    }
                }
            };
            (mode, Some(pic.clone()))
        } else {
            let mode = match text {
                None => Some("cycle".to_string()),
                Some(raw) => {
                    let normalized = raw.to_ascii_lowercase();
                    if normalized == "custom" {
                        return Err(CoreError::InvalidValue(
                            "display_mode 'custom' requires picture settings".to_string(),
                        ));
                    }
                    if SUPPORTED_DISPLAY_MODES.contains(&normalized.as_str()) {
                        Some(normalized)
                    } else {
                        return Err(CoreError::InvalidValue(format!(
                            "unsupported display_mode '{raw}'; expected one of: {}",
                            SUPPORTED_DISPLAY_MODES.join(", ")
                        )));
                    }
                }
            };
            (mode, None)
        }
    } else {
        (text, None)
    };

    let delta_limit = if action == "pointer_move" {
        BROWSER_ACTION_MAX_POINTER_DELTA
    } else {
        BROWSER_ACTION_MAX_SCROLL_DELTA
    };

    for (name, value) in [("dx", req.dx), ("dy", req.dy)] {
        if let Some(v) = value
            && (!v.is_finite() || !(-delta_limit..=delta_limit).contains(&v))
        {
            return Err(CoreError::InvalidValue(format!(
                "{name} must be finite and between -{delta_limit} and {delta_limit}"
            )));
        }
    }

    if matches!(action, "pointer_move" | "scroll_by") && req.dx.is_none() && req.dy.is_none() {
        return Err(CoreError::InvalidValue(format!(
            "dx or dy is required when action is '{action}'"
        )));
    }

    Ok(ValidatedBrowserAction {
        action,
        amount: req.amount,
        zoom_percent: req.zoom_percent,
        selector,
        text,
        dx: req.dx,
        dy: req.dy,
        submit: req.submit,
        picture,
        from_peer,
    })
}

fn default_monitor_scale() -> f64 {
    1.0
}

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopWindowInfo {
    pub id: String,
    pub title: String,
    pub app: String,
    pub active: bool,
    pub minimized: bool,
    pub maximized: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowActionRequest {
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_peer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowActionEvent {
    pub id: String,
    pub action: String,
    pub target_device: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_peer: Option<String>,
    pub created_at: DateTime<Utc>,
}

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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowActionResponse {
    pub ok: bool,
    pub id: String,
    pub action: String,
    pub target_device: String,
    pub delivered_sse: bool,
    pub timed_out: bool,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<Vec<DesktopWindowInfo>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitors: Option<Vec<DesktopMonitorInfo>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedWindowAction {
    pub action: &'static str,
    pub query: Option<String>,
    pub from_peer: Option<String>,
    pub wait_ms: u64,
}

fn validate_window_query(q: &str) -> Result<(), CoreError> {
    if q.chars().count() > MAX_WINDOW_QUERY_CHARS {
        return Err(CoreError::InvalidValue(format!(
            "window query must not exceed {MAX_WINDOW_QUERY_CHARS} characters"
        )));
    }
    if q.chars().any(|c| c.is_control()) {
        return Err(CoreError::InvalidValue(
            "window query must not contain control characters".to_string(),
        ));
    }
    Ok(())
}

/// Validate and normalize a [`WindowActionRequest`] against the remote desktop window control contract.
pub fn validate_window_action_request(
    req: &WindowActionRequest,
) -> Result<ValidatedWindowAction, CoreError> {
    let action = normalize_window_action(&req.action).ok_or_else(|| {
        CoreError::InvalidValue(format!(
            "unsupported window action '{}'; expected one of: {}",
            req.action.trim(),
            SUPPORTED_WINDOW_ACTIONS.join(", ")
        ))
    })?;

    let query = if window_action_requires_query(action) {
        let q = req
            .query
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                CoreError::InvalidValue(format!(
                    "non-empty query is required when action is '{action}'"
                ))
            })?;
        validate_window_query(q)?;
        Some(q.to_string())
    } else if action == "screenshot" {
        match req.query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(q) => {
                validate_window_query(q)?;
                Some(q.to_string())
            }
            None => None,
        }
    } else {
        None
    };

    let from_peer = req
        .from_peer
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let default_wait_ms = if action == "screenshot" {
        DEFAULT_WINDOW_SCREENSHOT_WAIT_MS
    } else {
        DEFAULT_WINDOW_ACTION_WAIT_MS
    };
    let wait_ms = req
        .wait_ms
        .unwrap_or(default_wait_ms)
        .clamp(MIN_WINDOW_ACTION_WAIT_MS, MAX_WINDOW_ACTION_WAIT_MS);

    Ok(ValidatedWindowAction {
        action,
        query,
        from_peer,
        wait_ms,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceMessage {
    pub id: String,
    pub mode: MessageMode,
    pub status: MessageStatus,
    pub agent_peer: String,
    pub harness: HarnessKind,
    pub host: String,
    pub project: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_nickname: Option<String>,
    pub spoken_text: String,
    pub lang: String,
    pub voice_id: String,
    #[serde(default)]
    pub choices: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<MessageLink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<AttachmentRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intro_audio_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intro_duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_via: Option<ReplyVia>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reply_attachments: Vec<AttachmentRef>,
    pub created_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replied_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateMessageRequest {
    pub mode: MessageMode,
    pub agent_peer: String,
    pub harness: HarnessKind,
    pub host: String,
    pub project: String,
    #[serde(default)]
    pub session_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    pub spoken_text: String,
    #[serde(default = "default_lang")]
    pub lang: String,
    #[serde(default)]
    pub voice_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f32>,
    #[serde(default)]
    pub choices: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<MessageLink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_ids: Vec<String>,
}

fn default_lang() -> String {
    "en".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateMessageResponse {
    pub message: VoiceMessage,
    #[serde(default)]
    pub tts_warning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_voice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_style_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplyRequest {
    pub text: String,
    pub via: ReplyVia,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplyResponse {
    pub message: VoiceMessage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkAllReadResponse {
    pub dismissed_count: usize,
    pub unread_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaitResponse {
    pub id: String,
    pub status: MessageStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<ReplyVia>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reply_attachments: Vec<AttachmentRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replied_at: Option<DateTime<Utc>>,
    pub timed_out: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscribeResponse {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub duration_ms: u64,
    pub inference_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker_verified: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker_score: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker_rejected: Option<bool>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DictionaryEntry {
    pub from: String,
    pub to: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DictionaryConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub use_builtin_dev_terms: bool,
    #[serde(default)]
    pub entries: Vec<DictionaryEntry>,
}

impl Default for DictionaryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            use_builtin_dev_terms: true,
            entries: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DictionaryResponse {
    pub config: DictionaryConfig,
    pub builtin_entries: Vec<DictionaryEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateDictionaryRequest {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub use_builtin_dev_terms: Option<bool>,
    #[serde(default)]
    pub entries: Option<Vec<DictionaryEntry>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeakerProfileStatus {
    pub model_ready: bool,
    pub enrolled: bool,
    pub sample_count: usize,
    pub enabled: bool,
    pub threshold: f32,
    pub apply_to_ptt: bool,
    #[serde(default)]
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateSpeakerSettingsRequest {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub threshold: Option<f32>,
    #[serde(default)]
    pub apply_to_ptt: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeakerEnrollResponse {
    pub status: SpeakerProfileStatus,
    pub sample_duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeakerVerifyResponse {
    pub verified: bool,
    pub score: f32,
    pub threshold: f32,
    pub enrolled: bool,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub device_id: String,
    pub label: String,
    pub platform: String,
    pub is_active_speaker: bool,
    pub dnd_enabled: bool,
    pub last_seen_at: DateTime<Utc>,
    #[serde(default)]
    pub online: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_code: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterDeviceRequest {
    pub device_id: String,
    pub label: String,
    pub platform: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_code: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientDiagnosticRequest {
    pub event: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_code: Option<u32>,
    #[serde(default)]
    pub fields: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveSpeakerRequest {
    pub device_id: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DndRequest {
    pub device_id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushSubscriptionRequest {
    pub device_id: String,
    pub endpoint: String,
    pub p256dh: String,
    pub auth_secret: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoicePreset {
    pub id: String,
    pub label: String,
    pub description: String,
    pub accent: String,
    pub gender: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tempo: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style_hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TtsModelInfo {
    pub id: String,
    pub label: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionVoiceUpdate {
    pub peer: String,
    #[serde(default)]
    pub voice_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionSpeedUpdate {
    pub peer: String,
    #[serde(default)]
    pub speed: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoicesCatalogResponse {
    pub voices: Vec<VoicePreset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_voice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intro_voice: Option<String>,
    #[serde(default)]
    pub voice_speeds: std::collections::BTreeMap<String, f32>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub session_voices: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub session_speeds: std::collections::BTreeMap<String, f32>,
    pub tts_provider: String,
    #[serde(default = "default_preferred_voice_provider")]
    pub preferred_voice_provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_model: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<TtsModelInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_preset: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoicePreviewRequest {
    pub voice_id: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub pause_preset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoicePreviewResponse {
    pub voice_id: String,
    pub audio_url: String,
    pub duration_ms: u64,
    pub cached: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceSpeedUpdate {
    pub voice_id: String,
    pub speed: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateVoiceConfigRequest {
    #[serde(default)]
    pub default_voice: Option<String>,
    #[serde(default)]
    pub intro_voice: Option<String>,
    #[serde(default)]
    pub voice_speed: Option<VoiceSpeedUpdate>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub session_voice: Option<SessionVoiceUpdate>,
    #[serde(default)]
    pub session_speed: Option<SessionSpeedUpdate>,
    #[serde(default)]
    pub pause_preset: Option<String>,
    #[serde(default)]
    pub preferred_voice_provider: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionNicknameUpdate {
    pub peer: String,
    #[serde(default)]
    pub nickname: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchConfigResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_target: Option<String>,
    #[serde(default)]
    pub friendly_names_enabled: bool,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub session_nicknames: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub session_order: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateDispatchConfigRequest {
    #[serde(default)]
    pub default_target: Option<String>,
    #[serde(default)]
    pub friendly_names_enabled: Option<bool>,
    #[serde(default)]
    pub session_nickname: Option<SessionNicknameUpdate>,
    #[serde(default)]
    pub session_order: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfigInfo {
    pub version: String,
    pub tts_provider: String,
    pub stt_engine: String,
    pub default_preview_secs: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vapid_public_key: Option<String>,
    pub voices: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_dispatch_target: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamEvent {
    QueueSnapshot {
        messages: Vec<VoiceMessage>,
        #[serde(default)]
        dispatches: Vec<SentDispatchItem>,
        devices: Vec<DeviceInfo>,
        active_speaker_device_id: Option<String>,
        unread_count: usize,
    },
    MessageCreated {
        message: VoiceMessage,
        unread_count: usize,
    },
    MessageAudioReady {
        id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        audio_url: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    MessageReplied {
        message: VoiceMessage,
        unread_count: usize,
    },
    MessageDismissed {
        id: String,
        unread_count: usize,
    },
    DispatchSent {
        dispatch: SentDispatchItem,
    },
    DispatchDelivered {
        ids: Vec<String>,
        peer: String,
    },
    SpeakerChanged {
        active_speaker_device_id: Option<String>,
        devices: Vec<DeviceInfo>,
    },
    DndChanged {
        device_id: String,
        enabled: bool,
    },
    SessionOrderUpdated {
        session_order: Vec<String>,
    },
    OpenUrl(OpenUrlEvent),
    BrowserAction(BrowserActionEvent),
    WindowAction(WindowActionEvent),
}

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("invalid value: {0}")]
    InvalidValue(String),
    #[error("invalid duration '{0}': expected <number><ms|s|m|h|d>, e.g. 30s, 5m, 12h")]
    InvalidDuration(String),
}

/// Generate a sortable, collision-free message ID prefixed with `msg-`.
pub fn new_message_id() -> String {
    format!("msg-{}", ulid::Ulid::new())
}

/// Generate a sortable, collision-free dispatch ID prefixed with `disp-`.
pub fn new_dispatch_id() -> String {
    format!("disp-{}", ulid::Ulid::new())
}

/// Generate a sortable, collision-free remote open-URL event ID prefixed with `open-`.
pub fn new_open_url_id() -> String {
    format!("open-{}", ulid::Ulid::new())
}

/// Generate a sortable, collision-free remote browser action ID prefixed with `bact-`.
pub fn new_browser_action_id() -> String {
    format!("bact-{}", ulid::Ulid::new())
}

/// Generate a sortable, collision-free remote desktop window action ID prefixed with `wact-`.
pub fn new_window_action_id() -> String {
    format!("wact-{}", ulid::Ulid::new())
}

/// Generate a sortable, collision-free attachment ID prefixed with `att-`.
pub fn new_attachment_id() -> String {
    format!("att-{}", ulid::Ulid::new())
}

/// Validate that an attachment ID strictly matches `^att-[0-9A-Za-z]+$` (preventing path traversal).
pub fn is_valid_attachment_id(id: &str) -> bool {
    let Some(rest) = id.strip_prefix("att-") else {
        return false;
    };
    !rest.is_empty() && rest.len() <= 64 && rest.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Validate that a stored/local attachment file extension strictly matches `^[a-z0-9]{1,10}$`.
pub fn is_valid_attachment_ext(ext: &str) -> bool {
    !ext.is_empty()
        && ext.len() <= 10
        && ext
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// Extract a strictly validated lowercase extension (`^[a-z0-9]{1,10}$`) from a filename
/// (ignoring any directory path components). Returns `None` when absent or invalid.
pub fn sanitized_extension_from_filename(filename: &str) -> Option<String> {
    let base = filename.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let (stem, ext) = base.rsplit_once('.')?;
    if stem.trim().is_empty() || stem.chars().all(|c| c == '.') {
        return None;
    }
    let lower = ext.trim().to_ascii_lowercase();
    is_valid_attachment_ext(&lower).then_some(lower)
}

/// Map a supported attachment MIME type to its canonical file extension.
pub fn attachment_ext_for_mime(mime: &str) -> &'static str {
    let media = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match media.as_str() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/svg+xml" => "svg",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/webm" => "webm",
        "video/x-matroska" => "mkv",
        "audio/ogg" => "ogg",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/mpeg" => "mp3",
        "application/pdf" => "pdf",
        "application/vnd.android.package-archive" => "apk",
        "application/java-archive" => "jar",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        "application/zip" => "zip",
        "application/gzip" => "gz",
        "application/x-tar" => "tar",
        "application/vnd.debian.binary-package" => "deb",
        "text/plain" => "txt",
        "text/markdown" => "md",
        "text/csv" => "csv",
        "application/json" => "json",
        "text/xml" | "application/xml" => "xml",
        "text/html" => "html",
        _ => "bin",
    }
}

/// Derive the canonical local/stored file extension for an attachment using its optional
/// sanitized filename and MIME type, preserving magic-byte-verified media extensions while
/// honoring safe `[a-z0-9]{1,10}` filename extensions for code, markup, and binary packages.
pub fn attachment_local_ext(filename: Option<&str>, mime: &str) -> String {
    let media = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let hint_ext = filename.and_then(sanitized_extension_from_filename);

    match media.as_str() {
        "image/png" => "png".to_string(),
        "image/jpeg" | "image/jpg" => "jpg".to_string(),
        "image/webp" => "webp".to_string(),
        "image/gif" => "gif".to_string(),
        "application/pdf" => "pdf".to_string(),
        "application/gzip" => "gz".to_string(),
        "application/x-tar" => "tar".to_string(),
        "application/vnd.debian.binary-package" => "deb".to_string(),
        "application/vnd.android.package-archive" => "apk".to_string(),
        "application/java-archive" => "jar".to_string(),
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => {
            "docx".to_string()
        }
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx".to_string(),
        "application/zip" => "zip".to_string(),
        "audio/ogg" => "ogg".to_string(),
        "audio/wav" | "audio/x-wav" => "wav".to_string(),
        "audio/mpeg" => "mp3".to_string(),
        "video/mp4" => {
            if hint_ext.as_deref() == Some("mov") {
                "mov".to_string()
            } else {
                "mp4".to_string()
            }
        }
        "video/webm" => {
            if hint_ext.as_deref() == Some("mkv") {
                "mkv".to_string()
            } else {
                "webm".to_string()
            }
        }
        _ => hint_ext.unwrap_or_else(|| attachment_ext_for_mime(&media).to_string()),
    }
}

/// Deterministically assign a Kokoro English voice based on the agent peer name
/// so concurrent agents stay recognizable by voice.
pub fn deterministic_voice_for_peer(peer: &str) -> &'static str {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in peer.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let idx = (hash as usize) % KOKORO_EN_VOICES.len();
    KOKORO_EN_VOICES[idx]
}

/// Deterministically assign a friendly English callsign based on the agent peer name
/// using FNV-1a hashing.
pub fn deterministic_friendly_name_for_peer(peer: &str) -> &'static str {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in peer.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let idx = (hash as usize) % FRIENDLY_AGENT_NAMES.len();
    FRIENDLY_AGENT_NAMES[idx]
}

/// Parse durations like `500ms`, `30s`, `5m`, `12h`, `1d`.
pub fn parse_duration(raw: &str) -> Result<Duration, CoreError> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(CoreError::InvalidDuration(raw.to_string()));
    }
    let (num_str, mult_ms): (&str, u64) = if let Some(n) = s.strip_suffix("ms") {
        (n, 1)
    } else if let Some(n) = s.strip_suffix('s') {
        (n, 1_000)
    } else if let Some(n) = s.strip_suffix('m') {
        (n, 60_000)
    } else if let Some(n) = s.strip_suffix('h') {
        (n, 3_600_000)
    } else if let Some(n) = s.strip_suffix('d') {
        (n, 86_400_000)
    } else {
        return Err(CoreError::InvalidDuration(raw.to_string()));
    };

    let n: u64 = num_str
        .parse()
        .map_err(|_| CoreError::InvalidDuration(raw.to_string()))?;
    let total_ms = n
        .checked_mul(mult_ms)
        .ok_or_else(|| CoreError::InvalidDuration(raw.to_string()))?;
    Ok(Duration::from_millis(total_ms))
}

/// Check whether `s` begins with `http://` or `https://` (case-insensitive, UTF-8 safe).
pub fn is_http_scheme(s: &str) -> bool {
    s.get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
        || s.get(..7)
            .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
}

/// Extract the host portion of an `http://` or `https://` URL, if present.
pub fn extract_http_host(url: &str) -> Option<String> {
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
        return None;
    };

    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(authority);
    let host = if host_port.starts_with('[') {
        host_port
            .split_once(']')
            .map(|(h, _)| format!("{h}]"))
            .filter(|h| h.len() > 2)
    } else {
        let h = host_port.split(':').next().unwrap_or("");
        (!h.is_empty()).then(|| h.to_string())
    }?;

    (!host.is_empty()).then_some(host)
}

/// Trim and validate that `raw` is a safe `http://` or `https://` URL with a host,
/// length <= [`MAX_HTTP_URL_CHARS`], and no whitespace or control characters.
pub fn validate_http_url(raw: &str) -> Result<String, CoreError> {
    let url = raw.trim();
    if url.is_empty() {
        return Err(CoreError::InvalidValue(
            "link url must not be empty".to_string(),
        ));
    }
    if url.chars().count() > MAX_HTTP_URL_CHARS {
        return Err(CoreError::InvalidValue(format!(
            "link url must not exceed {MAX_HTTP_URL_CHARS} characters"
        )));
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(CoreError::InvalidValue(
            "link url must not contain whitespace or control characters".to_string(),
        ));
    }
    if !is_http_scheme(url) {
        return Err(CoreError::InvalidValue(
            "link url must start with http:// or https://".to_string(),
        ));
    }
    if extract_http_host(url).is_none() {
        return Err(CoreError::InvalidValue(
            "link url must include a valid host".to_string(),
        ));
    }
    Ok(url.to_string())
}

/// Clamp a link label to [`MAX_MESSAGE_LINK_LABEL_CHARS`] characters after trimming.
pub fn clamp_link_label(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= MAX_MESSAGE_LINK_LABEL_CHARS {
        trimmed.to_string()
    } else {
        trimmed
            .chars()
            .take(MAX_MESSAGE_LINK_LABEL_CHARS)
            .collect::<String>()
            .trim_end()
            .to_string()
    }
}

/// Derive a clean fallback button label from an HTTP(S) URL (e.g. `"Open example.com"`).
pub fn derive_link_label(url: &str) -> String {
    let label = match extract_http_host(url) {
        Some(host) => format!("Open {host}"),
        None => "Open link".to_string(),
    };
    clamp_link_label(&label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_durations() {
        assert_eq!(parse_duration("250ms").unwrap(), Duration::from_millis(250));
        assert_eq!(parse_duration("30s").unwrap(), Duration::from_secs(30));
        assert_eq!(parse_duration("5m").unwrap(), Duration::from_secs(300));
        assert_eq!(parse_duration("12h").unwrap(), Duration::from_secs(43_200));
        assert_eq!(parse_duration("2d").unwrap(), Duration::from_secs(172_800));
        assert!(parse_duration("").is_err());
        assert!(parse_duration("10w").is_err());
        assert!(parse_duration("abc").is_err());
    }

    #[test]
    fn deterministic_voice_assignment_is_stable() {
        let v1 = deterministic_voice_for_peer("agy-project-a");
        let v2 = deterministic_voice_for_peer("agy-project-a");
        assert_eq!(v1, v2);
        assert!(KOKORO_EN_VOICES.contains(&v1));
    }

    #[test]
    fn deterministic_friendly_name_assignment_is_stable() {
        let n1 = deterministic_friendly_name_for_peer("agy-project-a");
        let n2 = deterministic_friendly_name_for_peer("agy-project-a");
        assert_eq!(n1, n2);
        assert!(FRIENDLY_AGENT_NAMES.contains(&n1));
    }

    #[test]
    fn stream_event_round_trips_json() {
        let evt = StreamEvent::DndChanged {
            device_id: "desktop-linux".to_string(),
            enabled: true,
        };
        let json = serde_json::to_string(&evt).unwrap();
        assert!(json.contains("\"type\":\"dnd_changed\""));
        let decoded: StreamEvent = serde_json::from_str(&json).unwrap();
        match decoded {
            StreamEvent::DndChanged { device_id, enabled } => {
                assert_eq!(device_id, "desktop-linux");
                assert!(enabled);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn dispatch_protocol_types_serialize_kebab_case_source() {
        let session = RoutableSession {
            id: "voxloop:agy-demo-1234".to_string(),
            peer: "agy-demo-1234".to_string(),
            harness: HarnessKind::Agy,
            host: "workstation".to_string(),
            project: "demo".to_string(),
            title: Some("Demo Session".to_string()),
            nickname: Some("Maya".to_string()),
            source: SessionSource::Voxloop,
            listening: true,
            last_seen_at: Utc::now(),
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        };
        let json = serde_json::to_string(&session).unwrap();
        assert!(json.contains("\"source\":\"voxloop\""));
        assert!(!json.contains("last_interaction_at"));
        let decoded: RoutableSession = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, session);

        let mut interacted = session.clone();
        interacted.last_interaction_at = Some(Utc::now());
        let interacted_json = serde_json::to_string(&interacted).unwrap();
        assert!(interacted_json.contains("\"last_interaction_at\":"));
        let decoded_interacted: RoutableSession = serde_json::from_str(&interacted_json).unwrap();
        assert_eq!(decoded_interacted, interacted);

        let bus_send = DispatchSendRequest {
            peer: "claude-web-abcd".to_string(),
            source: SessionSource::AgentBus,
            text: "Check staging logs".to_string(),
            device_id: Some("phone-1".to_string()),
            attachment_ids: Vec::new(),
        };
        let bus_json = serde_json::to_string(&bus_send).unwrap();
        assert!(bus_json.contains("\"source\":\"agent-bus\""));

        let sent_item = SentDispatchItem {
            id: "disp-01TEST".to_string(),
            peer: "agy-demo-1234".to_string(),
            source: SessionSource::Voxloop,
            project: Some("demo".to_string()),
            title: Some("Demo Session".to_string()),
            text: "Run tests".to_string(),
            from_device: None,
            delivered: false,
            created_at: Utc::now(),
            delivered_at: None,
            attachments: Vec::new(),
        };
        let sent_evt = StreamEvent::DispatchSent {
            dispatch: sent_item.clone(),
        };
        let sent_evt_json = serde_json::to_string(&sent_evt).unwrap();
        assert!(sent_evt_json.contains("\"type\":\"dispatch_sent\""));
        assert!(sent_evt_json.contains("\"source\":\"voxloop\""));
        assert!(!sent_evt_json.contains("\"delivered_at\""));

        let delivered_evt = StreamEvent::DispatchDelivered {
            ids: vec!["disp-01TEST".to_string()],
            peer: "agy-demo-1234".to_string(),
        };
        let delivered_evt_json = serde_json::to_string(&delivered_evt).unwrap();
        assert!(delivered_evt_json.contains("\"type\":\"dispatch_delivered\""));
        let decoded_delivered: StreamEvent = serde_json::from_str(&delivered_evt_json).unwrap();
        match decoded_delivered {
            StreamEvent::DispatchDelivered { ids, peer } => {
                assert_eq!(ids, vec!["disp-01TEST"]);
                assert_eq!(peer, "agy-demo-1234");
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn message_audio_ready_event_round_trips_json() {
        let ready = StreamEvent::MessageAudioReady {
            id: "msg-01READY".to_string(),
            audio_url: Some("/api/v1/voice/audio/abc.opus".to_string()),
            duration_ms: Some(1400),
            error: None,
        };
        let ready_json = serde_json::to_string(&ready).unwrap();
        assert!(ready_json.contains("\"type\":\"message_audio_ready\""));
        assert!(!ready_json.contains("\"error\""));
        match serde_json::from_str::<StreamEvent>(&ready_json).unwrap() {
            StreamEvent::MessageAudioReady {
                id,
                audio_url,
                duration_ms,
                error,
            } => {
                assert_eq!(id, "msg-01READY");
                assert_eq!(audio_url.as_deref(), Some("/api/v1/voice/audio/abc.opus"));
                assert_eq!(duration_ms, Some(1400));
                assert_eq!(error, None);
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        let failed = StreamEvent::MessageAudioReady {
            id: "msg-01FAIL".to_string(),
            audio_url: None,
            duration_ms: None,
            error: Some("tts unavailable".to_string()),
        };
        let failed_json = serde_json::to_string(&failed).unwrap();
        assert!(failed_json.contains("\"type\":\"message_audio_ready\""));
        assert!(!failed_json.contains("\"audio_url\""));
        assert!(!failed_json.contains("\"duration_ms\""));
        assert!(failed_json.contains("\"error\":\"tts unavailable\""));
    }

    #[test]
    fn message_links_validate_derive_and_skip_when_empty() {
        let req = CreateMessageRequest {
            mode: MessageMode::Notify,
            agent_peer: "agy-demo-1234".to_string(),
            harness: HarnessKind::Agy,
            host: "worker-1".to_string(),
            project: "demo".to_string(),
            session_title: None,
            nickname: None,
            spoken_text: "Ready.".to_string(),
            lang: "en".to_string(),
            voice_id: None,
            speed: None,
            choices: Vec::new(),
            links: Vec::new(),
            attachment_ids: Vec::new(),
        };
        let empty_json = serde_json::to_string(&req).unwrap();
        assert!(!empty_json.contains("\"links\""));
        assert!(!empty_json.contains("\"speed\""));
        assert!(!empty_json.contains("\"attachment_ids\""));

        let decoded: CreateMessageRequest = serde_json::from_str(&empty_json).unwrap();
        assert!(decoded.links.is_empty());
        assert_eq!(decoded.speed, None);
        assert!(decoded.attachment_ids.is_empty());

        let with_speed = CreateMessageRequest {
            speed: Some(1.25),
            attachment_ids: vec!["att-01TESTATTACHMENT00000000".to_string()],
            ..req
        };
        let speed_json = serde_json::to_string(&with_speed).unwrap();
        assert!(speed_json.contains("\"speed\":1.25"));
        assert!(speed_json.contains("\"attachment_ids\":[\"att-01TESTATTACHMENT00000000\"]"));
        let decoded_speed: CreateMessageRequest = serde_json::from_str(&speed_json).unwrap();
        assert_eq!(decoded_speed.speed, Some(1.25));
        assert_eq!(
            decoded_speed.attachment_ids,
            vec!["att-01TESTATTACHMENT00000000".to_string()]
        );

        assert_eq!(
            validate_http_url("  https://example.com/a?x=1&y=2  ").unwrap(),
            "https://example.com/a?x=1&y=2"
        );
        assert_eq!(
            derive_link_label("https://artifacts.example.com/plan?x=1"),
            "Open artifacts.example.com"
        );
        assert_eq!(derive_link_label("not-a-url"), "Open link");
        assert!(validate_http_url("javascript:alert(1)").is_err());
        assert!(validate_http_url("file:///etc/passwd").is_err());
        assert!(validate_http_url("https://example.com/has space").is_err());
        assert!(validate_http_url("https://").is_err());
    }

    #[test]
    fn pause_preset_validation_normalizes_valid_and_rejects_invalid() {
        assert_eq!(normalize_pause_preset(DEFAULT_TTS_PAUSE_PRESET), Some("off"));
        for preset in TTS_PAUSE_PRESETS {
            assert_eq!(normalize_pause_preset(preset), Some(*preset));
        }
        assert_eq!(normalize_pause_preset("  BRISK "), Some("brisk"));
        assert_eq!(normalize_pause_preset("Studio"), Some("studio"));
        assert_eq!(normalize_pause_preset(""), None);
        assert_eq!(normalize_pause_preset("   "), None);
        assert_eq!(normalize_pause_preset("turbo"), None);
        assert_eq!(normalize_pause_preset("auto"), None);
    }

    #[test]
    fn session_speed_and_preview_speed_serde_round_trip() {
        let mut catalog = VoicesCatalogResponse {
            voices: Vec::new(),
            default_voice: None,
            intro_voice: None,
            voice_speeds: std::collections::BTreeMap::new(),
            session_voices: std::collections::BTreeMap::new(),
            session_speeds: std::collections::BTreeMap::new(),
            tts_provider: "openai_compat".to_string(),
            preferred_voice_provider: DEFAULT_PREFERRED_VOICE_PROVIDER.to_string(),
            active_model: None,
            models: Vec::new(),
            pause_preset: None,
        };
        let empty_json = serde_json::to_string(&catalog).unwrap();
        assert!(!empty_json.contains("\"session_speeds\""));

        catalog
            .session_speeds
            .insert("agy-demo-1234".to_string(), 1.25);
        let filled_json = serde_json::to_string(&catalog).unwrap();
        assert!(filled_json.contains("\"session_speeds\":{\"agy-demo-1234\":1.25}"));
        let decoded_catalog: VoicesCatalogResponse = serde_json::from_str(&filled_json).unwrap();
        assert_eq!(decoded_catalog, catalog);

        let update = UpdateVoiceConfigRequest {
            session_speed: Some(SessionSpeedUpdate {
                peer: "agy-demo-1234".to_string(),
                speed: Some(1.15),
            }),
            ..Default::default()
        };
        let update_json = serde_json::to_string(&update).unwrap();
        let decoded_update: UpdateVoiceConfigRequest = serde_json::from_str(&update_json).unwrap();
        assert_eq!(decoded_update, update);

        let clear_update: UpdateVoiceConfigRequest =
            serde_json::from_str(r#"{"session_speed":{"peer":"agy-demo-1234","speed":null}}"#)
                .unwrap();
        assert_eq!(
            clear_update.session_speed,
            Some(SessionSpeedUpdate {
                peer: "agy-demo-1234".to_string(),
                speed: None,
            })
        );

        let preview = VoicePreviewRequest {
            voice_id: "en-GB-Chirp3-HD-Charon".to_string(),
            text: None,
            model_id: None,
            pause_preset: None,
            speed: Some(1.3),
        };
        let preview_json = serde_json::to_string(&preview).unwrap();
        assert!(preview_json.contains("\"speed\":1.3"));
        let decoded_preview: VoicePreviewRequest = serde_json::from_str(&preview_json).unwrap();
        assert_eq!(decoded_preview, preview);

        let preview_no_speed: VoicePreviewRequest =
            serde_json::from_str(r#"{"voice_id":"af_heart"}"#).unwrap();
        assert_eq!(preview_no_speed.speed, None);
    }

    #[test]
    fn validate_http_url_strictly_allows_http_and_https_only() {
        assert_eq!(
            validate_http_url("  https://example.com/path?a=1&b=2#sec  ").unwrap(),
            "https://example.com/path?a=1&b=2#sec"
        );
        assert_eq!(
            validate_http_url("HTTP://localhost:8080/status?ok=true").unwrap(),
            "HTTP://localhost:8080/status?ok=true"
        );
        assert_eq!(
            validate_http_url("http://[::1]:3000/test").unwrap(),
            "http://[::1]:3000/test"
        );

        for rejected in [
            "",
            "   ",
            "file:///etc/passwd",
            "FILE:///C:/Windows/win.ini",
            "javascript:alert(1)",
            "JAVASCRIPT:void(0)",
            "ms-msdt:/id PCWDiagnostic",
            "ms-msdt:/id",
            "intent://scan/#Intent;scheme=zxing;end",
            "data:text/html,<script>alert(1)</script>",
            "vbscript:msgbox(1)",
            "https://example.com/line1\nline2",
            "https://example.com/line1\rline2",
            "https://example.com/has space",
            "https://example.com/has\ttab",
            "https://example.com/\x00null",
            "/etc/passwd",
            "example.com/no-scheme",
            "https://",
            "http:///no-host",
        ] {
            assert!(
                validate_http_url(rejected).is_err(),
                "expected validate_http_url to reject {rejected:?}"
            );
        }

        let too_long = format!("https://example.com/{}", "a".repeat(MAX_HTTP_URL_CHARS));
        assert!(validate_http_url(&too_long).is_err());
    }

    #[test]
    fn open_url_event_round_trips_stream_event_json() {
        let evt = StreamEvent::OpenUrl(OpenUrlEvent {
            id: "open-01TEST".to_string(),
            url: "https://artifacts.example.com/artifacts/demo/".to_string(),
            label: Some("Demo plan".to_string()),
            from_peer: Some("agy-voxloop-1234".to_string()),
            target_device: "windows-abc123".to_string(),
            created_at: Utc::now(),
        });
        let json = serde_json::to_string(&evt).unwrap();
        assert!(json.contains("\"type\":\"open_url\""));
        assert!(json.contains("\"target_device\":\"windows-abc123\""));
        let decoded: StreamEvent = serde_json::from_str(&json).unwrap();
        match decoded {
            StreamEvent::OpenUrl(open) => {
                assert_eq!(open.id, "open-01TEST");
                assert_eq!(open.url, "https://artifacts.example.com/artifacts/demo/");
                assert_eq!(open.label.as_deref(), Some("Demo plan"));
                assert_eq!(open.from_peer.as_deref(), Some("agy-voxloop-1234"));
                assert_eq!(open.target_device, "windows-abc123");
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn dictionary_types_deserialize_defaults() {
        let entry: DictionaryEntry =
            serde_json::from_str(r#"{"from":"main claw","to":"Main Claude"}"#).unwrap();
        assert_eq!(entry.from, "main claw");
        assert_eq!(entry.to, "Main Claude");
        assert!(entry.enabled);

        let cfg: DictionaryConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(cfg, DictionaryConfig::default());
        assert!(cfg.enabled);
        assert!(cfg.use_builtin_dev_terms);
        assert!(cfg.entries.is_empty());
    }

    #[test]
    fn preferred_voice_provider_normalization_matching_and_serde() {
        assert_eq!(
            normalize_preferred_voice_provider(DEFAULT_PREFERRED_VOICE_PROVIDER),
            Some("all")
        );
        assert_eq!(normalize_preferred_voice_provider("  ALL "), Some("all"));
        assert_eq!(
            normalize_preferred_voice_provider("google_chirp"),
            Some("google_chirp")
        );
        assert_eq!(
            normalize_preferred_voice_provider("  Google "),
            Some("google_chirp")
        );
        assert_eq!(normalize_preferred_voice_provider("LOCAL"), Some("local"));
        assert_eq!(normalize_preferred_voice_provider(""), None);
        assert_eq!(normalize_preferred_voice_provider("elevenlabs"), None);

        assert!(is_google_chirp_voice("en-GB-Chirp3-HD-Charon"));
        assert!(is_google_chirp_voice("nl-nl-chirp3-hd-sulafat"));
        assert!(!is_google_chirp_voice("bm_george"));
        assert!(!is_google_chirp_voice("uk_london_male"));

        assert!(voice_matches_provider_preference("google_chirp", "all"));
        assert!(voice_matches_provider_preference("openai_compat", "all"));
        assert!(voice_matches_provider_preference(
            "google_chirp",
            "google_chirp"
        ));
        assert!(voice_matches_provider_preference("google_chirp", "google"));
        assert!(!voice_matches_provider_preference(
            "openai_compat",
            "google_chirp"
        ));
        assert!(!voice_matches_provider_preference(
            "local_kokoro",
            "google_chirp"
        ));
        assert!(voice_matches_provider_preference("openai_compat", "local"));
        assert!(voice_matches_provider_preference("local_kokoro", "local"));
        assert!(!voice_matches_provider_preference("google_chirp", "local"));

        // Older JSON without preferred_voice_provider defaults to "all".
        let legacy_catalog: VoicesCatalogResponse =
            serde_json::from_str(r#"{"voices":[],"tts_provider":"local_kokoro"}"#).unwrap();
        assert_eq!(legacy_catalog.preferred_voice_provider, "all");

        let update: UpdateVoiceConfigRequest =
            serde_json::from_str(r#"{"preferred_voice_provider":"google_chirp"}"#).unwrap();
        assert_eq!(
            update.preferred_voice_provider.as_deref(),
            Some("google_chirp")
        );
    }

    #[test]
    fn attachment_types_validate_id_and_round_trip_with_backward_compat() {
        let id = new_attachment_id();
        assert!(id.starts_with("att-"));
        assert!(is_valid_attachment_id(&id));
        assert!(!is_valid_attachment_id(""));
        assert!(!is_valid_attachment_id("att-"));
        assert!(!is_valid_attachment_id("msg-01TEST"));
        assert!(!is_valid_attachment_id("att-../etc/passwd"));
        assert!(!is_valid_attachment_id("att-01.png"));
        assert!(!is_valid_attachment_id("att-01/02"));

        assert_eq!(attachment_ext_for_mime("image/png"), "png");
        assert_eq!(attachment_ext_for_mime("image/jpeg; charset=binary"), "jpg");
        assert_eq!(attachment_ext_for_mime("IMAGE/WEBP"), "webp");
        assert_eq!(attachment_ext_for_mime("image/gif"), "gif");
        assert_eq!(attachment_ext_for_mime("image/svg+xml"), "svg");
        assert_eq!(attachment_ext_for_mime("video/mp4"), "mp4");
        assert_eq!(attachment_ext_for_mime("video/webm"), "webm");
        assert_eq!(attachment_ext_for_mime("audio/ogg"), "ogg");
        assert_eq!(attachment_ext_for_mime("audio/wav"), "wav");
        assert_eq!(attachment_ext_for_mime("audio/mpeg"), "mp3");
        assert_eq!(attachment_ext_for_mime("application/pdf"), "pdf");
        assert_eq!(
            attachment_ext_for_mime("application/vnd.android.package-archive"),
            "apk"
        );
        assert_eq!(attachment_ext_for_mime("application/zip"), "zip");
        assert_eq!(attachment_ext_for_mime("application/gzip"), "gz");
        assert_eq!(
            attachment_ext_for_mime("application/vnd.debian.binary-package"),
            "deb"
        );
        assert_eq!(attachment_ext_for_mime("text/plain; charset=utf-8"), "txt");
        assert_eq!(attachment_ext_for_mime("text/markdown"), "md");
        assert_eq!(attachment_ext_for_mime("text/csv"), "csv");
        assert_eq!(attachment_ext_for_mime("application/json"), "json");
        assert_eq!(attachment_ext_for_mime("text/xml"), "xml");
        assert_eq!(attachment_ext_for_mime("application/xml"), "xml");
        assert_eq!(attachment_ext_for_mime("text/html"), "html");
        assert_eq!(attachment_ext_for_mime("application/octet-stream"), "bin");

        assert!(is_valid_attachment_ext("pdf"));
        assert!(is_valid_attachment_ext("appimage"));
        assert!(!is_valid_attachment_ext(""));
        assert!(!is_valid_attachment_ext("PDF"));
        assert!(!is_valid_attachment_ext("../evil"));
        assert!(!is_valid_attachment_ext("waytoolongext"));

        assert_eq!(
            sanitized_extension_from_filename("../../app-release.APK").as_deref(),
            Some("apk")
        );
        assert_eq!(sanitized_extension_from_filename(".gitignore"), None);
        assert_eq!(sanitized_extension_from_filename("noext"), None);

        assert_eq!(
            attachment_local_ext(Some("app-release.apk"), "application/vnd.android.package-archive"),
            "apk"
        );
        assert_eq!(attachment_local_ext(Some("demo.mp4"), "video/mp4"), "mp4");
        assert_eq!(attachment_local_ext(Some("clip.mov"), "video/mp4"), "mov");
        assert_eq!(
            attachment_local_ext(Some("index.html"), "text/plain; charset=utf-8"),
            "html"
        );
        assert_eq!(
            attachment_local_ext(Some("setup.exe"), "application/octet-stream"),
            "exe"
        );
        assert_eq!(
            attachment_local_ext(Some("spec.pdf"), "application/pdf"),
            "pdf"
        );
        assert_eq!(
            attachment_local_ext(Some("spoof.exe"), "image/png"),
            "png"
        );

        let att = AttachmentRef {
            id: id.clone(),
            url: format!("{API_PREFIX}/attachments/{id}"),
            mime: "image/png".to_string(),
            width: Some(1280),
            height: Some(720),
            bytes: 4096,
            filename: None,
            local_path: None,
        };
        let att_json = serde_json::to_string(&att).unwrap();
        assert!(!att_json.contains("local_path"));
        assert!(!att_json.contains("filename"));
        let decoded: AttachmentRef = serde_json::from_str(&att_json).unwrap();
        assert_eq!(decoded, att);

        let pdf_att = AttachmentRef {
            id: id.clone(),
            url: format!("{API_PREFIX}/attachments/{id}"),
            mime: "application/pdf".to_string(),
            width: None,
            height: None,
            bytes: 8192,
            filename: Some("report.pdf".to_string()),
            local_path: None,
        };
        let pdf_json = serde_json::to_string(&pdf_att).unwrap();
        assert!(pdf_json.contains("\"filename\":\"report.pdf\""));
        let decoded_pdf: AttachmentRef = serde_json::from_str(&pdf_json).unwrap();
        assert_eq!(decoded_pdf, pdf_att);

        // Older clients omitting attachment_ids / attachments deserialize cleanly.
        let req: DispatchSendRequest =
            serde_json::from_str(r#"{"peer":"agy-1","source":"voxloop","text":"hi"}"#).unwrap();
        assert!(req.attachment_ids.is_empty());
        assert!(!serde_json::to_string(&req).unwrap().contains("attachment_ids"));

        let reply: ReplyRequest =
            serde_json::from_str(r#"{"text":"ok","via":"text"}"#).unwrap();
        assert!(reply.attachment_ids.is_empty());
        assert!(!serde_json::to_string(&reply).unwrap().contains("attachment_ids"));

        // DeviceInfo defaults `online` to false when omitted and round-trips when set.
        let offline_dev: DeviceInfo = serde_json::from_str(
            r#"{"device_id":"web-1","label":"Browser","platform":"web","is_active_speaker":false,"dnd_enabled":false,"last_seen_at":"2026-01-01T00:00:00Z"}"#,
        )
        .unwrap();
        assert!(!offline_dev.online);
        let online_dev = DeviceInfo {
            online: true,
            ..offline_dev
        };
        let encoded = serde_json::to_string(&online_dev).unwrap();
        assert!(encoded.contains("\"online\":true"));
        let decoded_dev: DeviceInfo = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded_dev, online_dev);
    }

    #[test]
    fn browser_action_event_round_trips_and_validates_contract() {
        let id = new_browser_action_id();
        assert!(id.starts_with("bact-"));

        let evt = StreamEvent::BrowserAction(BrowserActionEvent {
            id: "bact-01TEST".to_string(),
            action: "scroll_down".to_string(),
            target_device: "tv-a1b2c3d4".to_string(),
            amount: Some(0.75),
            zoom_percent: Some(125),
            selector: None,
            text: None,
            dx: None,
            dy: None,
            submit: None,
            picture: None,
            from_peer: Some("agy-demo-1234".to_string()),
            created_at: Utc::now(),
        });
        let json = serde_json::to_string(&evt).unwrap();
        let val: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(val["type"], "browser_action");
        assert_eq!(val["id"], "bact-01TEST");
        assert_eq!(val["action"], "scroll_down");
        assert_eq!(val["target_device"], "tv-a1b2c3d4");
        assert_eq!(val["amount"], 0.75);
        assert_eq!(val["zoom_percent"], 125);
        assert!(val["selector"].is_null());
        assert!(val["text"].is_null());
        assert!(val.get("dx").is_none());
        assert!(val.get("dy").is_none());
        assert!(val.get("submit").is_none());
        assert!(val.get("picture").is_none());
        assert_eq!(val["from_peer"], "agy-demo-1234");

        let decoded: StreamEvent = serde_json::from_str(&json).unwrap();
        match decoded {
            StreamEvent::BrowserAction(ba) => {
                assert_eq!(ba.id, "bact-01TEST");
                assert_eq!(ba.action, "scroll_down");
                assert_eq!(ba.target_device, "tv-a1b2c3d4");
                assert_eq!(ba.amount, Some(0.75));
                assert_eq!(ba.zoom_percent, Some(125));
                assert_eq!(ba.selector, None);
                assert_eq!(ba.text, None);
                assert_eq!(ba.dx, None);
                assert_eq!(ba.dy, None);
                assert_eq!(ba.submit, None);
                assert_eq!(ba.picture, None);
                assert_eq!(ba.from_peer.as_deref(), Some("agy-demo-1234"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        // Touchpad / input_text fields serialize when set
        let move_evt = StreamEvent::BrowserAction(BrowserActionEvent {
            id: "bact-02MOVE".to_string(),
            action: "pointer_move".to_string(),
            target_device: "tv-a1b2c3d4".to_string(),
            amount: None,
            zoom_percent: None,
            selector: None,
            text: None,
            dx: Some(0.25),
            dy: Some(-0.5),
            submit: None,
            picture: None,
            from_peer: None,
            created_at: Utc::now(),
        });
        let move_val: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&move_evt).unwrap()).unwrap();
        assert_eq!(move_val["dx"], 0.25);
        assert_eq!(move_val["dy"], -0.5);

        // display_mode picture settings round-trip through StreamEvent::BrowserAction
        let custom_pic = TvPictureSettings {
            contrast: 0.92,
            brightness: -12.0,
            saturation: 1.05,
            warmth: 14.0,
            black_level: 16.0,
            white_level: 235.0,
        };
        let pic_evt = StreamEvent::BrowserAction(BrowserActionEvent {
            id: "bact-03PIC".to_string(),
            action: "display_mode".to_string(),
            target_device: "tv-a1b2c3d4".to_string(),
            amount: None,
            zoom_percent: None,
            selector: None,
            text: Some("custom".to_string()),
            dx: None,
            dy: None,
            submit: None,
            picture: Some(custom_pic.clone()),
            from_peer: None,
            created_at: Utc::now(),
        });
        let pic_json = serde_json::to_string(&pic_evt).unwrap();
        match serde_json::from_str::<StreamEvent>(&pic_json).unwrap() {
            StreamEvent::BrowserAction(ba) => {
                assert_eq!(ba.text.as_deref(), Some("custom"));
                assert_eq!(ba.picture, Some(custom_pic.clone()));
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        let base_req = BrowserActionRequest {
            action: "scroll_down".to_string(),
            device: Some("tv".to_string()),
            amount: Some(0.75),
            zoom_percent: None,
            selector: None,
            text: None,
            dx: None,
            dy: None,
            submit: None,
            picture: None,
            from_peer: Some("  agy-1 ".to_string()),
        };
        let validated = validate_browser_action_request(&base_req).unwrap();
        assert_eq!(validated.action, "scroll_down");
        assert_eq!(validated.amount, Some(0.75));
        assert_eq!(validated.from_peer.as_deref(), Some("agy-1"));

        // Reject unknown action
        assert!(
            validate_browser_action_request(&BrowserActionRequest {
                action: "explode".to_string(),
                ..base_req.clone()
            })
            .is_err()
        );

        // Reject invalid amount bounds / NaN
        for bad_amount in [0.01, 5.01, -1.0, f32::NAN, f32::INFINITY] {
            assert!(
                validate_browser_action_request(&BrowserActionRequest {
                    amount: Some(bad_amount),
                    ..base_req.clone()
                })
                .is_err()
            );
        }

        // zoom_set requires zoom_percent in 50..=300
        assert!(
            validate_browser_action_request(&BrowserActionRequest {
                action: "zoom_set".to_string(),
                amount: None,
                zoom_percent: None,
                ..base_req.clone()
            })
            .is_err()
        );
        assert!(
            validate_browser_action_request(&BrowserActionRequest {
                action: "zoom_set".to_string(),
                amount: None,
                zoom_percent: Some(49),
                ..base_req.clone()
            })
            .is_err()
        );
        assert!(
            validate_browser_action_request(&BrowserActionRequest {
                action: "zoom_set".to_string(),
                amount: None,
                zoom_percent: Some(301),
                ..base_req.clone()
            })
            .is_err()
        );
        assert!(
            validate_browser_action_request(&BrowserActionRequest {
                action: "zoom_set".to_string(),
                amount: None,
                zoom_percent: Some(125),
                ..base_req.clone()
            })
            .is_ok()
        );

        // click requires non-empty text or selector
        assert!(
            validate_browser_action_request(&BrowserActionRequest {
                action: "click".to_string(),
                amount: None,
                selector: Some("   ".to_string()),
                text: None,
                ..base_req.clone()
            })
            .is_err()
        );
        assert!(
            validate_browser_action_request(&BrowserActionRequest {
                action: "click".to_string(),
                amount: None,
                text: Some("Next".to_string()),
                ..base_req.clone()
            })
            .is_ok()
        );

        // pointer_move requires dx or dy in -2.0..=2.0
        assert!(
            validate_browser_action_request(&BrowserActionRequest {
                action: "pointer_move".to_string(),
                amount: None,
                ..base_req.clone()
            })
            .is_err()
        );
        assert!(
            validate_browser_action_request(&BrowserActionRequest {
                action: "pointer_move".to_string(),
                amount: None,
                dx: Some(2.5),
                ..base_req.clone()
            })
            .is_err()
        );
        assert!(
            validate_browser_action_request(&BrowserActionRequest {
                action: "pointer_move".to_string(),
                amount: None,
                dx: Some(0.5),
                dy: Some(-0.25),
                ..base_req.clone()
            })
            .is_ok()
        );

        // pointer_click needs no extra fields
        assert!(
            validate_browser_action_request(&BrowserActionRequest {
                action: "pointer_click".to_string(),
                amount: None,
                ..base_req.clone()
            })
            .is_ok()
        );

        // scroll_by requires dx or dy in -5.0..=5.0
        assert!(
            validate_browser_action_request(&BrowserActionRequest {
                action: "scroll_by".to_string(),
                amount: None,
                ..base_req.clone()
            })
            .is_err()
        );
        assert!(
            validate_browser_action_request(&BrowserActionRequest {
                action: "scroll_by".to_string(),
                amount: None,
                dy: Some(-5.5),
                ..base_req.clone()
            })
            .is_err()
        );
        assert!(
            validate_browser_action_request(&BrowserActionRequest {
                action: "scroll_by".to_string(),
                amount: None,
                dy: Some(1.5),
                ..base_req.clone()
            })
            .is_ok()
        );

        // input_text requires non-empty text
        assert!(
            validate_browser_action_request(&BrowserActionRequest {
                action: "input_text".to_string(),
                amount: None,
                text: Some("  ".to_string()),
                ..base_req.clone()
            })
            .is_err()
        );
        let typed = validate_browser_action_request(&BrowserActionRequest {
            action: "input_text".to_string(),
            amount: None,
            text: Some("hello tv".to_string()),
            submit: Some(true),
            ..base_req.clone()
        })
        .unwrap();
        assert_eq!(typed.text.as_deref(), Some("hello tv"));
        assert_eq!(typed.submit, Some(true));

        // display_mode defaults omitted/blank text to "cycle" and normalizes valid presets
        for raw_text in [None, Some("   ".to_string())] {
            let dm = validate_browser_action_request(&BrowserActionRequest {
                action: "display_mode".to_string(),
                amount: None,
                text: raw_text,
                ..base_req.clone()
            })
            .unwrap();
            assert_eq!(dm.action, "display_mode");
            assert_eq!(dm.text.as_deref(), Some("cycle"));
        }

        for (raw, expected) in [
            ("standard", "standard"),
            ("tv_range", "tv_range"),
            ("  TV_RANGE  ", "tv_range"),
            ("Soft", "soft"),
            ("VIVID", "vivid"),
            ("cycle", "cycle"),
        ] {
            let dm = validate_browser_action_request(&BrowserActionRequest {
                action: "DISPLAY_MODE".to_string(),
                amount: None,
                text: Some(raw.to_string()),
                ..base_req.clone()
            })
            .unwrap();
            assert_eq!(dm.action, "display_mode");
            assert_eq!(dm.text.as_deref(), Some(expected));
        }

        for bad_mode in ["hdr", "tv-range", "cinema", "custom"] {
            assert!(
                validate_browser_action_request(&BrowserActionRequest {
                    action: "display_mode".to_string(),
                    amount: None,
                    text: Some(bad_mode.to_string()),
                    ..base_req.clone()
                })
                .is_err()
            );
        }

        // TvPictureSettings presets and default
        assert_eq!(
            TvPictureSettings::for_preset("standard"),
            Some(TvPictureSettings::default())
        );
        assert_eq!(
            TvPictureSettings::for_preset("  TV_RANGE "),
            Some(TvPictureSettings {
                contrast: 1.00,
                brightness: 0.0,
                saturation: 1.00,
                warmth: 0.0,
                black_level: 16.0,
                white_level: 235.0,
            })
        );
        assert_eq!(
            TvPictureSettings::for_preset("soft"),
            Some(TvPictureSettings {
                contrast: 0.88,
                brightness: 0.0,
                saturation: 0.92,
                warmth: 8.0,
                black_level: 18.0,
                white_level: 234.0,
            })
        );
        assert_eq!(
            TvPictureSettings::for_preset("vivid"),
            Some(TvPictureSettings {
                contrast: 1.12,
                brightness: 0.0,
                saturation: 1.18,
                warmth: 0.0,
                black_level: 0.0,
                white_level: 255.0,
            })
        );
        assert_eq!(TvPictureSettings::for_preset("custom"), None);
        assert_eq!(TvPictureSettings::for_preset("cycle"), None);

        // display_mode with picture defaults omitted/blank text to "custom"
        for raw_text in [None, Some("   ".to_string())] {
            let dm = validate_browser_action_request(&BrowserActionRequest {
                action: "display_mode".to_string(),
                amount: None,
                text: raw_text,
                picture: Some(custom_pic.clone()),
                ..base_req.clone()
            })
            .unwrap();
            assert_eq!(dm.text.as_deref(), Some("custom"));
            assert_eq!(dm.picture, Some(custom_pic.clone()));
        }

        // display_mode with picture allows named presets and "custom", but rejects "cycle"
        let dm_soft = validate_browser_action_request(&BrowserActionRequest {
            action: "display_mode".to_string(),
            amount: None,
            text: Some("Soft".to_string()),
            picture: TvPictureSettings::for_preset("soft"),
            ..base_req.clone()
        })
        .unwrap();
        assert_eq!(dm_soft.text.as_deref(), Some("soft"));
        assert_eq!(dm_soft.picture, TvPictureSettings::for_preset("soft"));

        assert!(
            validate_browser_action_request(&BrowserActionRequest {
                action: "display_mode".to_string(),
                amount: None,
                text: Some("cycle".to_string()),
                picture: Some(custom_pic.clone()),
                ..base_req.clone()
            })
            .is_err()
        );

        // Reject out-of-range and non-finite picture settings
        let bad_pictures = [
            TvPictureSettings { contrast: 0.49, ..TvPictureSettings::default() },
            TvPictureSettings { contrast: 1.51, ..TvPictureSettings::default() },
            TvPictureSettings { contrast: f32::NAN, ..TvPictureSettings::default() },
            TvPictureSettings { brightness: -61.0, ..TvPictureSettings::default() },
            TvPictureSettings { brightness: 61.0, ..TvPictureSettings::default() },
            TvPictureSettings { saturation: -0.01, ..TvPictureSettings::default() },
            TvPictureSettings { saturation: 1.61, ..TvPictureSettings::default() },
            TvPictureSettings { warmth: -51.0, ..TvPictureSettings::default() },
            TvPictureSettings { warmth: f32::INFINITY, ..TvPictureSettings::default() },
            TvPictureSettings { black_level: -1.0, ..TvPictureSettings::default() },
            TvPictureSettings { black_level: 41.0, ..TvPictureSettings::default() },
            TvPictureSettings { white_level: 199.0, ..TvPictureSettings::default() },
            TvPictureSettings { white_level: 256.0, ..TvPictureSettings::default() },
        ];
        for bad_pic in bad_pictures {
            assert!(
                validate_browser_action_request(&BrowserActionRequest {
                    action: "display_mode".to_string(),
                    amount: None,
                    text: Some("custom".to_string()),
                    picture: Some(bad_pic),
                    ..base_req.clone()
                })
                .is_err()
            );
        }

        // Non-display_mode actions clear picture to None
        let non_dm = validate_browser_action_request(&BrowserActionRequest {
            action: "reload".to_string(),
            amount: None,
            picture: Some(custom_pic),
            ..base_req.clone()
        })
        .unwrap();
        assert_eq!(non_dm.picture, None);
    }

    #[test]
    fn window_action_event_round_trips_and_validates_contract() {
        let id = new_window_action_id();
        assert!(id.starts_with("wact-"));

        let evt = StreamEvent::WindowAction(WindowActionEvent {
            id: "wact-01TEST".to_string(),
            action: "focus".to_string(),
            target_device: "linux-desk-1".to_string(),
            query: Some("firefox".to_string()),
            from_peer: Some("agy-demo-1234".to_string()),
            created_at: Utc::now(),
        });
        let json = serde_json::to_string(&evt).unwrap();
        let val: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(val["type"], "window_action");
        assert_eq!(val["id"], "wact-01TEST");
        assert_eq!(val["action"], "focus");
        assert_eq!(val["target_device"], "linux-desk-1");
        assert_eq!(val["query"], "firefox");
        assert_eq!(val["from_peer"], "agy-demo-1234");
        assert!(val["created_at"].is_string());

        match serde_json::from_str::<StreamEvent>(&json).unwrap() {
            StreamEvent::WindowAction(wa) => {
                assert_eq!(wa.id, "wact-01TEST");
                assert_eq!(wa.action, "focus");
                assert_eq!(wa.target_device, "linux-desk-1");
                assert_eq!(wa.query.as_deref(), Some("firefox"));
                assert_eq!(wa.from_peer.as_deref(), Some("agy-demo-1234"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        // Result and response round-trip with windows list
        let win = DesktopWindowInfo {
            id: "win-1".to_string(),
            title: "Firefox".to_string(),
            app: "firefox".to_string(),
            active: true,
            minimized: false,
            maximized: true,
        };
        let res = WindowActionResult {
            id: "wact-01TEST".to_string(),
            ok: true,
            message: "Listed 1 window(s)".to_string(),
            windows: Some(vec![win.clone()]),
            monitors: None,
            attachment_id: None,
        };
        let res_json = serde_json::to_string(&res).unwrap();
        assert!(!res_json.contains("attachment_id"));
        assert!(!res_json.contains("monitors"));
        let decoded_res: WindowActionResult = serde_json::from_str(&res_json).unwrap();
        assert_eq!(decoded_res, res);

        // Monitor list round-trip and DesktopMonitorInfo serde defaults
        let mon_default: DesktopMonitorInfo = serde_json::from_str(
            r#"{"name":"DP-1","x":0,"y":0,"width":3840,"height":2160}"#,
        )
        .unwrap();
        assert_eq!(mon_default.model, "");
        assert_eq!(mon_default.scale, 1.0);
        assert!(!mon_default.portrait);
        assert!(!mon_default.active);

        let mon = DesktopMonitorInfo {
            name: "DP-2".to_string(),
            model: "LG UltraFine 27\"".to_string(),
            x: 3840,
            y: 0,
            width: 2160,
            height: 3840,
            scale: 1.5,
            portrait: true,
            active: true,
        };
        let mon_res = WindowActionResult {
            id: "wact-01MON".to_string(),
            ok: true,
            message: "Listed 2 monitor(s)".to_string(),
            windows: None,
            monitors: Some(vec![mon_default.clone(), mon.clone()]),
            attachment_id: None,
        };
        let mon_res_json = serde_json::to_string(&mon_res).unwrap();
        let decoded_mon_res: WindowActionResult = serde_json::from_str(&mon_res_json).unwrap();
        assert_eq!(decoded_mon_res, mon_res);

        let shot_res = WindowActionResult {
            id: "wact-01SHOT".to_string(),
            ok: true,
            message: "Captured monitor screenshot".to_string(),
            windows: None,
            monitors: None,
            attachment_id: Some("att-01SHOT123".to_string()),
        };
        let shot_res_json = serde_json::to_string(&shot_res).unwrap();
        let decoded_shot_res: WindowActionResult = serde_json::from_str(&shot_res_json).unwrap();
        assert_eq!(decoded_shot_res, shot_res);

        let resp = WindowActionResponse {
            ok: true,
            id: "wact-01TEST".to_string(),
            action: "list".to_string(),
            target_device: "linux-desk-1".to_string(),
            delivered_sse: true,
            timed_out: false,
            message: "Listed 1 window(s)".to_string(),
            windows: Some(vec![win]),
            monitors: Some(vec![mon_default, mon]),
            attachment_id: Some("att-01SHOT123".to_string()),
        };
        let resp_json = serde_json::to_string(&resp).unwrap();
        let decoded_resp: WindowActionResponse = serde_json::from_str(&resp_json).unwrap();
        assert_eq!(decoded_resp, resp);

        // Screenshot action: optional trimmed query & 10s default wait_ms
        assert!(!window_action_requires_query("screenshot"));
        assert!(!window_action_requires_query("list_monitors"));
        let shot_default = validate_window_action_request(&WindowActionRequest {
            action: "SCREENSHOT".to_string(),
            device: None,
            query: None,
            from_peer: None,
            wait_ms: None,
        })
        .unwrap();
        assert_eq!(shot_default.action, "screenshot");
        assert_eq!(shot_default.query, None);
        assert_eq!(shot_default.wait_ms, DEFAULT_WINDOW_SCREENSHOT_WAIT_MS);

        let shot_blank = validate_window_action_request(&WindowActionRequest {
            action: "screenshot".to_string(),
            device: None,
            query: Some("   ".to_string()),
            from_peer: None,
            wait_ms: None,
        })
        .unwrap();
        assert_eq!(shot_blank.query, None);

        for raw_q in [
            "  active ",
            "monitor",
            "monitor:DP-2",
            "  monitor:portrait  ",
            "monitor:2160x3840",
            "full",
            "  Mozilla Firefox  ",
        ] {
            let shot_q = validate_window_action_request(&WindowActionRequest {
                action: "screenshot".to_string(),
                device: None,
                query: Some(raw_q.to_string()),
                from_peer: None,
                wait_ms: Some(12_000),
            })
            .unwrap();
            assert_eq!(shot_q.action, "screenshot");
            assert_eq!(shot_q.query.as_deref(), Some(raw_q.trim()));
            assert_eq!(shot_q.wait_ms, 12_000);
        }

        assert!(
            validate_window_action_request(&WindowActionRequest {
                action: "screenshot".to_string(),
                device: None,
                query: Some("bad\nshot".to_string()),
                from_peer: None,
                wait_ms: None,
            })
            .is_err()
        );

        // list_monitors default wait_ms is 5000ms and ignores any query
        let list_mon = validate_window_action_request(&WindowActionRequest {
            action: "LIST_MONITORS".to_string(),
            device: None,
            query: Some("ignored".to_string()),
            from_peer: None,
            wait_ms: None,
        })
        .unwrap();
        assert_eq!(list_mon.action, "list_monitors");
        assert_eq!(list_mon.query, None);
        assert_eq!(list_mon.wait_ms, DEFAULT_WINDOW_ACTION_WAIT_MS);

        // Actions that ignore query
        for action in ["minimize_all", "restore_all", "list", "list_monitors"] {
            let validated = validate_window_action_request(&WindowActionRequest {
                action: action.to_uppercase(),
                device: None,
                query: Some("ignored".to_string()),
                from_peer: Some("  peer-1 ".to_string()),
                wait_ms: Some(100),
            })
            .unwrap();
            assert_eq!(validated.action, action);
            assert_eq!(validated.query, None);
            assert_eq!(validated.from_peer.as_deref(), Some("peer-1"));
            assert_eq!(validated.wait_ms, MIN_WINDOW_ACTION_WAIT_MS);
        }

        // Actions that require non-empty query
        for action in ["focus", "minimize", "maximize", "close", "launch"] {
            assert!(
                validate_window_action_request(&WindowActionRequest {
                    action: action.to_string(),
                    device: None,
                    query: None,
                    from_peer: None,
                    wait_ms: None,
                })
                .is_err()
            );
            assert!(
                validate_window_action_request(&WindowActionRequest {
                    action: action.to_string(),
                    device: None,
                    query: Some("   ".to_string()),
                    from_peer: None,
                    wait_ms: None,
                })
                .is_err()
            );
            let ok = validate_window_action_request(&WindowActionRequest {
                action: action.to_string(),
                device: Some("linux".to_string()),
                query: Some("  firefox ".to_string()),
                from_peer: None,
                wait_ms: Some(99_999),
            })
            .unwrap();
            assert_eq!(ok.action, action);
            assert_eq!(ok.query.as_deref(), Some("firefox"));
            assert_eq!(ok.wait_ms, MAX_WINDOW_ACTION_WAIT_MS);
        }

        // Reject invalid action, control chars, and overly long query
        assert!(
            validate_window_action_request(&WindowActionRequest {
                action: "explode".to_string(),
                device: None,
                query: None,
                from_peer: None,
                wait_ms: None,
            })
            .is_err()
        );
        assert!(
            validate_window_action_request(&WindowActionRequest {
                action: "focus".to_string(),
                device: None,
                query: Some("bad\nquery".to_string()),
                from_peer: None,
                wait_ms: None,
            })
            .is_err()
        );
        assert!(
            validate_window_action_request(&WindowActionRequest {
                action: "focus".to_string(),
                device: None,
                query: Some("a".repeat(MAX_WINDOW_QUERY_CHARS + 1)),
                from_peer: None,
                wait_ms: None,
            })
            .is_err()
        );
    }
}
