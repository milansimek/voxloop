use crate::agent_bus::{
    AgentBusError, agent_bus_candidate_rank, extract_session_hex_suffix, merge_sessions,
    normalized_dedupe_title, normalized_host, send_via_agent_bus, sort_merged_sessions,
};
use crate::attachments::{
    ATTACHMENT_RETENTION_MS, attachment_file_path, format_dispatch_body_for_agent_bus,
    inspect_attachment, max_attachment_upload_bytes, save_attachment_file,
};
use crate::dictionary::{
    apply_dictionary, builtin_dev_dictionary_entries, validate_dictionary_entries,
};
use crate::dispatch::{
    DispatchLlmConfig, apply_unaddressed_fallback, match_dispatch_at, match_dispatch_via_llm,
};
use crate::speaker::{MIN_EMBED_SAMPLES, effective_speaker_threshold, score_against_profile};
use crate::state::AppState;
use crate::store::{StoreError, StoredAttachment, StoredPushSubscription};
use crate::stt::filler::strip_filler_words;
use crate::stt::openai_compat::build_stt_prompt;
use crate::stt::{
    SILENCE_RMS_FLOOR, SttError, clip_duration_ms, decode_audio_to_pcm16k, passes_speech_gate,
    rms_energy,
};
use crate::tts::{
    SynthesizeOptions, TtsError, TtsProvider, default_kokoro_presets,
    estimate_duration_ms_from_text, pause_preset_cache_key_suffix, prepend_silence_to_audio,
    speed_cache_key_suffix, spoken_sender_name, tts_cache_hash,
};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use futures_util::stream::{self, Stream};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::{Instant, timeout_at};
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;
use tracing::warn;
use voxloop_core::{
    API_PREFIX, ActiveSpeakerRequest, AttachmentRef, BrowserActionEvent, BrowserActionRequest,
    BrowserActionResponse, ClientDiagnosticRequest, CreateMessageRequest, CreateMessageResponse,
    DEFAULT_PREFERRED_VOICE_PROVIDER, DEFAULT_TTS_PAUSE_PRESET, DeviceInfo, DictionaryResponse,
    DispatchConfigResponse, DispatchMatchRequest, DispatchMatchResponse, DispatchSendRequest,
    DispatchSendResponse, DispatchWaitResponse, DndRequest, FRIENDLY_AGENT_NAMES, HarnessKind,
    InboundDispatch, KOKORO_EN_VOICES, MAX_MESSAGE_ATTACHMENTS, MAX_MESSAGE_LINKS, MAX_TTS_SPEED,
    MIN_TTS_SPEED, MarkAllReadResponse,
    MessageLink, MessageMode, MessageStatus, OpenUrlEvent, OpenUrlRequest, OpenUrlResponse,
    PushSubscriptionRequest, RegisterDeviceRequest, RegisterSessionRequest, ReplyRequest,
    ReplyResponse, RoutableSession, SentDispatchItem, ServerConfigInfo, SessionSource,
    SpeakerEnrollResponse, SpeakerProfileStatus, SpeakerVerifyResponse, StreamEvent,
    TranscribeResponse, TtsModelInfo, UpdateDictionaryRequest, UpdateDispatchConfigRequest,
    UpdateSpeakerSettingsRequest, UpdateVoiceConfigRequest, UploadAttachmentResponse, VoiceMessage,
    VoicePreset, VoicePreviewRequest, VoicePreviewResponse, VoicesCatalogResponse, WaitResponse,
    WindowActionEvent, WindowActionRequest, WindowActionResponse, WindowActionResult,
    clamp_link_label, derive_link_label, deterministic_friendly_name_for_peer,
    deterministic_voice_for_peer, is_google_chirp_voice, is_valid_attachment_id, new_attachment_id,
    new_browser_action_id, new_message_id, new_open_url_id, new_window_action_id,
    normalize_pause_preset, normalize_preferred_voice_provider, parse_duration,
    validate_browser_action_request, validate_http_url, validate_window_action_request,
    voice_matches_provider_preference,
};

const MAX_AUDIO_UPLOAD_BYTES: usize = 25 * 1024 * 1024;
const DEFAULT_WAIT_SECS: u64 = 300;
const MAX_WAIT_SECS: u64 = 86_400;
const SESSION_MAX_AGE_SECS: i64 = 86_400;
const OFFLINE_WEB_DEVICE_TTL_SECS: i64 = 5 * 60;
const OFFLINE_DEVICE_TTL_SECS: i64 = 4 * 3600;
const MAX_APP_VERSION_CHARS: usize = 64;
const MAX_DIAGNOSTIC_EVENT_CHARS: usize = 64;
const MAX_DIAGNOSTIC_FIELDS_BYTES: usize = 4096;
const SHORT_CLIP_SPEAKER_GRACE_MAX_DURATION_MS: u64 = 2_200;
const SHORT_CLIP_SPEAKER_GRACE_MARGIN: f32 = 0.14;
const SHORT_CLIP_SPEAKER_GRACE_FLOOR: f32 = 0.32;
const SHORT_CLIP_SWITCH_MAX_TARGET_WORDS: usize = 8;
const SHORT_CLIP_BARE_ADDRESS_MAX_WORDS: usize = 6;
const UNADDRESSED_FALLBACK_ROUTES: &[&str] = &["default", "sole_session", "active_notify", "none"];
const DEFAULT_VOICE_PREVIEW_TEXT: &str = "Good morning! The staging migration finished cleanly with zero errors across forty two tables. Should I roll out version two to production right now, or wait until you review the dashboard?";

const TRUSTED_DESKTOP_ORIGINS: &[&str] = &[
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
    "http://localhost:5173",
    "http://127.0.0.1:5173",
];

fn is_trusted_desktop_origin(origin: &str) -> bool {
    TRUSTED_DESKTOP_ORIGINS
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(origin.trim()))
}

pub fn build_router(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(|origin: &HeaderValue, _| {
            origin
                .to_str()
                .map(is_trusted_desktop_origin)
                .unwrap_or(false)
        }))
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            HeaderName::from_static("x-filename"),
            HeaderName::from_static("x-voxloop-client-version"),
        ]);

    let api = Router::new()
        .route("/health", get(health))
        .route("/config", get(get_config))
        .route("/voices", get(list_voices_route))
        .route("/voices/preview", post(preview_voice_route))
        .route("/voices/config", put(update_voice_config_route))
        .route("/messages", get(list_messages).post(create_message))
        .route("/messages/mark-all-read", post(mark_all_messages_read))
        .route("/messages/{id}", get(get_message))
        .route("/messages/{id}/wait", get(wait_for_message))
        .route("/messages/{id}/reply", post(reply_message))
        .route("/messages/{id}/dismiss", post(dismiss_message))
        .route(
            "/transcribe",
            post(transcribe_audio).layer(DefaultBodyLimit::max(MAX_AUDIO_UPLOAD_BYTES)),
        )
        .route(
            "/dictionary",
            get(get_dictionary_route).put(update_dictionary_route),
        )
        .route(
            "/speaker",
            get(get_speaker_status).delete(delete_speaker_profile),
        )
        .route("/speaker/settings", put(update_speaker_settings))
        .route(
            "/speaker/enroll",
            post(enroll_speaker_sample).layer(DefaultBodyLimit::max(MAX_AUDIO_UPLOAD_BYTES)),
        )
        .route(
            "/speaker/verify",
            post(verify_speaker_sample).layer(DefaultBodyLimit::max(MAX_AUDIO_UPLOAD_BYTES)),
        )
        .route("/audio/{hash}", get(get_audio))
        .route("/previews/{bucket}/{filename}", get(get_voice_preview))
        .route(
            "/attachments",
            post(upload_attachment_route)
                .layer(DefaultBodyLimit::max(max_attachment_upload_bytes() + 256 * 1024)),
        )
        .route("/attachments/{id}", get(get_attachment_route))
        .route("/stream", get(stream_events))
        .route("/devices", get(list_devices))
        .route("/devices/register", post(register_device))
        .route("/devices/active-speaker", post(claim_active_speaker))
        .route("/devices/dnd", post(set_dnd))
        .route("/devices/{id}/diagnostics", post(post_device_diagnostics))
        .route("/push/subscribe", post(subscribe_push))
        .route("/sessions", get(list_sessions))
        .route("/sessions/register", post(register_session))
        .route("/sessions/{peer}/wait", get(wait_for_session_dispatch))
        .route("/sessions/{peer}/stream", get(stream_session_dispatch))
        .route("/dispatches", get(list_dispatches_route))
        .route(
            "/dispatch/config",
            get(get_dispatch_config_route).put(update_dispatch_config_route),
        )
        .route("/dispatch/match", post(match_dispatch_route))
        .route("/dispatch/send", post(send_dispatch_route))
        .route("/open", post(open_url_route))
        .route("/browser/action", post(browser_action_route))
        .route("/desktop/window", post(window_action_route))
        .route("/desktop/window/result", post(window_action_result_route));

    let mut router = Router::new()
        .nest(API_PREFIX, api)
        .with_state(state.clone())
        .layer(cors)
        .layer(TraceLayer::new_for_http());

    let releases_dir = state.config.data_dir.join("releases");
    if releases_dir.is_dir() {
        router = router.nest_service("/downloads", ServeDir::new(releases_dir));
    }

    if let Some(ref web_dir) = state.config.web_dir
        && web_dir.is_dir()
    {
        let index_path = web_dir.join("index.html");
        let serve_dir = ServeDir::new(web_dir).fallback(ServeFile::new(index_path));
        let web_router = Router::new()
            .fallback_service(serve_dir)
            .layer(axum::middleware::from_fn(web_static_cache_headers));
        router = router.fallback_service(web_router);
    }

    router
}

async fn web_static_cache_headers(
    req: Request,
    next: axum::middleware::Next,
) -> Response {
    let path = req.uri().path().to_string();
    let mut resp = next.run(req).await;
    if !resp.headers().contains_key(header::CACHE_CONTROL) {
        let value = if path.starts_with("/assets/") {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache, no-store, must-revalidate"
        };
        resp.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static(value));
    }
    resp
}

// ---------------------------------------------------------------------------
// Error type
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn bad_request(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: msg.into(),
        }
    }

    fn unauthorized(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            message: msg.into(),
        }
    }

    fn forbidden(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            message: msg.into(),
        }
    }

    fn not_found(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: msg.into(),
        }
    }

    fn conflict(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: msg.into(),
        }
    }

    fn payload_too_large(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            message: msg.into(),
        }
    }

    fn service_unavailable(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            message: msg.into(),
        }
    }

    fn bad_gateway(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_GATEWAY,
            message: msg.into(),
        }
    }

    fn internal(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: msg.into(),
        }
    }
}

impl From<StoreError> for ApiError {
    fn from(err: StoreError) -> Self {
        match err {
            StoreError::NotFound(msg) => Self::not_found(msg),
            other => Self::internal(other.to_string()),
        }
    }
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        if !self.status.is_success() {
            tracing::warn!(
                status = %self.status,
                error = %self.message,
                "api error response"
            );
        }
        (
            self.status,
            Json(ErrorBody {
                error: self.message,
            }),
        )
            .into_response()
    }
}

// ---------------------------------------------------------------------------
// Guards
// ---------------------------------------------------------------------------

fn check_bearer_auth(headers: &HeaderMap, expected_token: Option<&str>) -> Result<(), ApiError> {
    let Some(expected) = expected_token else {
        return Ok(());
    };
    let Some(auth_val) = headers.get(header::AUTHORIZATION) else {
        return Err(ApiError::unauthorized("missing Authorization Bearer token"));
    };
    let Ok(auth_str) = auth_val.to_str() else {
        return Err(ApiError::unauthorized("malformed Authorization header"));
    };
    let Some(provided) = auth_str.strip_prefix("Bearer ") else {
        return Err(ApiError::unauthorized("expected Bearer authorization scheme"));
    };
    if !constant_time_eq(provided.as_bytes(), expected.as_bytes()) {
        return Err(ApiError::unauthorized("invalid Bearer token"));
    }
    Ok(())
}

/// Allows either a valid Bearer token (CLI / agents / external tools) OR a trusted
/// same-origin / desktop WebView UI request (matching `register_device` / `create_dispatch`).
/// Unauthenticated non-browser callers (no `Sec-Fetch-Site: same-origin` and no trusted desktop
/// `Origin`) still require a valid Bearer token when `expected_token` is configured.
fn check_bearer_or_trusted_ui(
    headers: &HeaderMap,
    expected_token: Option<&str>,
) -> Result<(), ApiError> {
    if headers.contains_key(header::AUTHORIZATION) {
        return check_bearer_auth(headers, expected_token);
    }
    if expected_token.is_none() {
        return check_sec_fetch_site(headers);
    }
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok())
        && is_trusted_desktop_origin(origin)
    {
        return Ok(());
    }
    if let Some(site) = headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        && site.trim().eq_ignore_ascii_case("same-origin")
    {
        return Ok(());
    }
    Err(ApiError::unauthorized("missing Authorization Bearer token"))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Guards browser-initiated mutation endpoints against cross-site request forgery.
/// Non-browser CLI clients that do not send `Sec-Fetch-Site` pass through.
fn check_sec_fetch_site(headers: &HeaderMap) -> Result<(), ApiError> {
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok())
        && is_trusted_desktop_origin(origin)
    {
        return Ok(());
    }
    let Some(val) = headers.get("sec-fetch-site") else {
        return Ok(());
    };
    let Ok(site) = val.to_str() else {
        return Err(ApiError::forbidden("malformed Sec-Fetch-Site header"));
    };
    let lower = site.trim().to_ascii_lowercase();
    if matches!(lower.as_str(), "same-origin" | "same-site" | "none") {
        Ok(())
    } else {
        Err(ApiError::forbidden(format!(
            "cross-site request blocked (Sec-Fetch-Site: {site})"
        )))
    }
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct OkResponse {
    ok: bool,
}

async fn health() -> Json<OkResponse> {
    Json(OkResponse { ok: true })
}

async fn get_config(State(state): State<AppState>) -> Json<ServerConfigInfo> {
    let tts_provider = state
        .tts
        .as_ref()
        .map(|tts| tts.display_name())
        .unwrap_or_else(|| state.config.tts_provider.as_str().to_string());
    Json(ServerConfigInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        tts_provider,
        stt_engine: state.stt.engine_name(),
        default_preview_secs: state.config.default_preview_secs,
        vapid_public_key: Some(state.push.public_key_b64().to_string()),
        voices: KOKORO_EN_VOICES.iter().map(|s| (*s).to_string()).collect(),
        default_dispatch_target: effective_default_dispatch_target(&state),
    })
}

const SETTING_FRIENDLY_NAMES: &str = "dispatch_friendly_names";
const SETTING_SESSION_NICKNAMES: &str = "session_nicknames";
const SETTING_SESSION_ORDER: &str = "session_order";
const SETTING_TTS_PAUSE_PRESET: &str = "tts_pause_preset";
const SETTING_TTS_SESSION_SPEEDS: &str = "tts_session_speeds";
const MAX_NICKNAME_CHARS: usize = 32;
const MAX_SESSION_ORDER_ENTRIES: usize = 500;

fn effective_default_dispatch_target(state: &AppState) -> Option<String> {
    match state.store.get_setting("dispatch_default_target") {
        Ok(Some(v)) => {
            let trimmed = v.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Ok(None) | Err(_) => None,
    }
}

fn sanitize_nickname(raw: Option<&str>) -> Option<String> {
    let cleaned: String = raw?
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clamped: String = trimmed.chars().take(MAX_NICKNAME_CHARS).collect();
    let final_str = clamped.trim();
    if final_str.is_empty() {
        None
    } else {
        Some(final_str.to_string())
    }
}

fn effective_friendly_names_enabled(state: &AppState) -> bool {
    match state.store.get_setting(SETTING_FRIENDLY_NAMES) {
        Ok(Some(v)) => v.trim().eq_ignore_ascii_case("true"),
        Ok(None) | Err(_) => false,
    }
}

fn effective_session_nicknames(state: &AppState) -> BTreeMap<String, String> {
    let Ok(Some(raw)) = state.store.get_setting(SETTING_SESSION_NICKNAMES) else {
        return BTreeMap::new();
    };
    let Ok(parsed) = serde_json::from_str::<BTreeMap<String, String>>(&raw) else {
        return BTreeMap::new();
    };
    parsed
        .into_iter()
        .filter_map(|(peer, nick)| {
            let p = peer.trim();
            let n = sanitize_nickname(Some(&nick))?;
            if p.is_empty() {
                None
            } else {
                Some((p.to_string(), n))
            }
        })
        .collect()
}

fn save_session_nicknames(
    state: &AppState,
    nicknames: &BTreeMap<String, String>,
) -> Result<(), ApiError> {
    if nicknames.is_empty() {
        state.store.delete_setting(SETTING_SESSION_NICKNAMES)?;
    } else {
        let json = serde_json::to_string(nicknames).map_err(|e| {
            ApiError::internal(format!("failed serializing session nicknames: {e}"))
        })?;
        state.store.set_setting(SETTING_SESSION_NICKNAMES, &json)?;
    }
    Ok(())
}

fn sanitize_session_order(order: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut cleaned = Vec::new();
    for raw in order {
        let peer = raw.trim();
        if peer.is_empty() {
            continue;
        }
        if seen.insert(peer) {
            cleaned.push(peer.to_string());
            if cleaned.len() >= MAX_SESSION_ORDER_ENTRIES {
                break;
            }
        }
    }
    cleaned
}

fn effective_session_order(state: &AppState) -> Vec<String> {
    let Ok(Some(raw)) = state.store.get_setting(SETTING_SESSION_ORDER) else {
        return Vec::new();
    };
    let Ok(parsed) = serde_json::from_str::<Vec<String>>(&raw) else {
        return Vec::new();
    };
    sanitize_session_order(&parsed)
}

fn save_session_order(state: &AppState, order: &[String]) -> Result<Vec<String>, StoreError> {
    let cleaned = sanitize_session_order(order);
    if cleaned.is_empty() {
        state.store.delete_setting(SETTING_SESSION_ORDER)?;
    } else {
        let json = serde_json::to_string(&cleaned)?;
        state.store.set_setting(SETTING_SESSION_ORDER, &json)?;
    }
    Ok(cleaned)
}

fn build_dispatch_config(state: &AppState) -> DispatchConfigResponse {
    DispatchConfigResponse {
        default_target: effective_default_dispatch_target(state),
        friendly_names_enabled: effective_friendly_names_enabled(state),
        session_nicknames: effective_session_nicknames(state),
        session_order: effective_session_order(state),
    }
}

fn friendly_name_base_index(peer: &str) -> usize {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in peer.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    (hash as usize) % FRIENDLY_AGENT_NAMES.len()
}

fn resolve_session_nicknames(
    sessions: &mut [RoutableSession],
    overrides: &BTreeMap<String, String>,
    friendly_names_enabled: bool,
) {
    let mut used: HashSet<String> = HashSet::new();

    for session in sessions.iter_mut() {
        let explicit = overrides
            .get(session.peer.trim())
            .cloned()
            .or_else(|| sanitize_nickname(session.nickname.as_deref()));
        if let Some(ref name) = explicit {
            used.insert(name.to_ascii_lowercase());
        }
        session.nickname = explicit;
    }

    if !friendly_names_enabled {
        return;
    }

    // Assign auto names in deterministic peer order so collisions never swap on heartbeats.
    let mut unassigned: Vec<usize> = sessions
        .iter()
        .enumerate()
        .filter_map(|(i, s)| s.nickname.is_none().then_some(i))
        .collect();
    unassigned.sort_by(|&a, &b| sessions[a].peer.cmp(&sessions[b].peer));

    let pool_len = FRIENDLY_AGENT_NAMES.len();
    for idx in unassigned {
        let base = friendly_name_base_index(&sessions[idx].peer);
        let mut chosen = FRIENDLY_AGENT_NAMES[base];
        for offset in 0..pool_len {
            let candidate = FRIENDLY_AGENT_NAMES[(base + offset) % pool_len];
            if !used.contains(&candidate.to_ascii_lowercase()) {
                chosen = candidate;
                break;
            }
        }
        used.insert(chosen.to_ascii_lowercase());
        sessions[idx].nickname = Some(chosen.to_string());
    }
}

fn resolve_sender_nickname(
    state: &AppState,
    agent_peer: &str,
    req_nickname: Option<&str>,
    stored_session_nickname: Option<String>,
    friendly_names_enabled: bool,
) -> Option<String> {
    let session_nicknames = effective_session_nicknames(state);
    session_nicknames
        .get(agent_peer)
        .cloned()
        .or_else(|| req_nickname.map(str::to_string))
        .or(stored_session_nickname)
        .or_else(|| {
            if !friendly_names_enabled {
                return None;
            }
            if let Ok(mut recent) = state.store.list_recent_sessions(SESSION_MAX_AGE_SECS)
                && recent.iter().any(|s| s.peer == agent_peer)
            {
                resolve_session_nicknames(&mut recent, &session_nicknames, true);
                if let Some(resolved) = recent
                    .into_iter()
                    .find(|s| s.peer == agent_peer)
                    .and_then(|s| s.nickname)
                {
                    return Some(resolved);
                }
            }
            Some(deterministic_friendly_name_for_peer(agent_peer).to_string())
        })
}

fn apply_agent_self_rename(
    state: &AppState,
    peer: &str,
    new_name: &str,
    update_sessions_table: bool,
) -> Result<(), ApiError> {
    let updated_row = if update_sessions_table {
        state.store.update_session_nickname(peer, Some(new_name))? > 0
    } else {
        true
    };
    let mut overrides = effective_session_nicknames(state);
    if updated_row {
        // Clear any conflicting manual override so the agent's latest --name takes effect immediately.
        if overrides.remove(peer).is_some() {
            save_session_nicknames(state, &overrides)?;
        }
    } else {
        // Peer has no standalone sessions row (e.g. agent-bus only); persist override directly.
        overrides.insert(peer.to_string(), new_name.to_string());
        save_session_nicknames(state, &overrides)?;
    }
    Ok(())
}

fn effective_default_voice(state: &AppState) -> Option<String> {
    match state.store.get_setting("tts_default_voice") {
        Ok(Some(v)) => {
            let trimmed = v.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Ok(None) | Err(_) => state.config.default_voice.clone(),
    }
}

fn effective_intro_voice(state: &AppState) -> Option<String> {
    match state.store.get_setting("tts_intro_voice") {
        Ok(Some(v)) => {
            let trimmed = v.trim();
            if trimmed.is_empty()
                || trimmed.eq_ignore_ascii_case("none")
                || trimmed.eq_ignore_ascii_case("off")
            {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Ok(None) | Err(_) => state.config.intro_voice.clone(),
    }
}

fn normalize_voice_speed(speed: f32) -> f32 {
    let clamped = speed.clamp(MIN_TTS_SPEED, MAX_TTS_SPEED);
    (clamped * 100.0).round() / 100.0
}

fn validate_tts_speed(speed: f32, field_name: &str) -> Result<f32, ApiError> {
    if !speed.is_finite() {
        return Err(ApiError::bad_request(format!(
            "{field_name} must be finite"
        )));
    }
    if !(MIN_TTS_SPEED..=MAX_TTS_SPEED).contains(&speed) {
        return Err(ApiError::bad_request(format!(
            "{field_name} must be between {MIN_TTS_SPEED:.2} and {MAX_TTS_SPEED:.2}"
        )));
    }
    Ok((speed * 100.0).round() / 100.0)
}

fn effective_voice_speeds(state: &AppState) -> BTreeMap<String, f32> {
    let Ok(Some(raw)) = state.store.get_setting("tts_voice_speeds") else {
        return BTreeMap::new();
    };
    let Ok(parsed) = serde_json::from_str::<BTreeMap<String, f32>>(&raw) else {
        return BTreeMap::new();
    };
    parsed
        .into_iter()
        .filter_map(|(k, v)| {
            let id = k.trim();
            if id.is_empty() || !v.is_finite() {
                return None;
            }
            let rounded = normalize_voice_speed(v);
            if (rounded - 1.0).abs() < 0.005 {
                None
            } else {
                Some((id.to_string(), rounded))
            }
        })
        .collect()
}

fn effective_speed_for_voice(state: &AppState, voice_id: &str) -> f32 {
    effective_voice_speeds(state)
        .get(voice_id.trim())
        .copied()
        .unwrap_or(1.0)
}

fn effective_session_voices(state: &AppState) -> BTreeMap<String, String> {
    let Ok(Some(raw)) = state.store.get_setting("tts_session_voices") else {
        return BTreeMap::new();
    };
    let Ok(parsed) = serde_json::from_str::<BTreeMap<String, String>>(&raw) else {
        return BTreeMap::new();
    };
    parsed
        .into_iter()
        .filter_map(|(peer, voice)| {
            let p = peer.trim();
            let v = voice.trim();
            if p.is_empty() || v.is_empty() {
                None
            } else {
                Some((p.to_string(), v.to_string()))
            }
        })
        .collect()
}

fn effective_session_voice(state: &AppState, peer: &str) -> Option<String> {
    let trimmed = peer.trim();
    if trimmed.is_empty() {
        return None;
    }
    effective_session_voices(state).remove(trimmed)
}

fn effective_session_speeds(state: &AppState) -> BTreeMap<String, f32> {
    let Ok(Some(raw)) = state.store.get_setting(SETTING_TTS_SESSION_SPEEDS) else {
        return BTreeMap::new();
    };
    let Ok(parsed) = serde_json::from_str::<BTreeMap<String, f32>>(&raw) else {
        return BTreeMap::new();
    };
    parsed
        .into_iter()
        .filter_map(|(peer, speed)| {
            let p = peer.trim();
            if p.is_empty() || !speed.is_finite() {
                return None;
            }
            Some((p.to_string(), normalize_voice_speed(speed)))
        })
        .collect()
}

fn effective_session_speed(state: &AppState, peer: &str) -> Option<f32> {
    let trimmed = peer.trim();
    if trimmed.is_empty() {
        return None;
    }
    effective_session_speeds(state).remove(trimmed)
}

fn effective_pause_preset(state: &AppState) -> &'static str {
    match state.store.get_setting(SETTING_TTS_PAUSE_PRESET) {
        Ok(Some(v)) => normalize_pause_preset(&v).unwrap_or(DEFAULT_TTS_PAUSE_PRESET),
        Ok(None) | Err(_) => DEFAULT_TTS_PAUSE_PRESET,
    }
}

fn effective_preferred_voice_provider(state: &AppState) -> &'static str {
    state
        .store
        .get_preferred_voice_provider()
        .unwrap_or(DEFAULT_PREFERRED_VOICE_PROVIDER)
}

fn voice_provider_for_id(voice_id: &str) -> &'static str {
    if is_google_chirp_voice(voice_id) {
        "google_chirp"
    } else {
        "local"
    }
}

fn is_english_voice_preset(voice: &VoicePreset) -> bool {
    let trimmed_id = voice.id.trim();
    if is_google_chirp_voice(trimmed_id) {
        return trimmed_id.len() >= 3 && trimmed_id[..3].eq_ignore_ascii_case("en-");
    }
    let accent = voice.accent.trim().to_ascii_lowercase();
    accent.is_empty()
        || matches!(
            accent.as_str(),
            "en" | "english"
                | "us"
                | "uk"
                | "gb"
                | "au"
                | "ca"
                | "ie"
                | "nz"
                | "american"
                | "british"
                | "australian"
                | "canadian"
                | "irish"
                | "scottish"
        )
        || accent.starts_with("en-")
        || accent.contains("english")
}

fn deterministic_pick_voice<'a>(peer: &str, voices: &'a [VoicePreset]) -> Option<&'a str> {
    if voices.is_empty() {
        return None;
    }
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in peer.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    Some(voices[(hash as usize) % voices.len()].id.as_str())
}

async fn fetch_catalog_voices(
    state: &AppState,
) -> (Vec<VoicePreset>, Option<String>, Vec<TtsModelInfo>) {
    match state.tts.as_ref() {
        Some(tts) => match tts.fetch_catalog().await {
            Some(catalog) => {
                let voices = if catalog.voices.is_empty() {
                    default_kokoro_presets()
                } else {
                    catalog.voices
                };
                (voices, catalog.active_model, catalog.models)
            }
            None => (default_kokoro_presets(), None, Vec::new()),
        },
        None => (default_kokoro_presets(), None, Vec::new()),
    }
}

#[derive(Debug, Clone, Default)]
struct ResolvedVoiceMetadata {
    voice_id: String,
    voice_label: Option<String>,
    style_hint: Option<String>,
}

fn resolve_message_voice_id_with_catalog(
    state: &AppState,
    agent_peer: &str,
    requested_voice: Option<&str>,
    catalog_voices: &[VoicePreset],
) -> String {
    // User's manual per-session voice pin always takes precedence.
    if let Some(pinned) = effective_session_voice(state, agent_peer) {
        return pinned;
    }

    let explicit_or_default = requested_voice
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| effective_default_voice(state));

    let is_auto_fallback = explicit_or_default.is_none();
    let candidate = explicit_or_default
        .unwrap_or_else(|| deterministic_voice_for_peer(agent_peer).to_string());

    let pref = effective_preferred_voice_provider(state);
    if pref == DEFAULT_PREFERRED_VOICE_PROVIDER {
        return candidate;
    }

    let candidate_matches_pref =
        voice_matches_provider_preference(voice_provider_for_id(&candidate), pref);

    if candidate_matches_pref && !is_auto_fallback {
        return candidate;
    }

    let matching: Vec<VoicePreset> = catalog_voices
        .iter()
        .filter(|v| voice_matches_provider_preference(voice_provider_for_id(&v.id), pref))
        .cloned()
        .collect();

    if matching.is_empty() {
        return candidate;
    }

    if candidate_matches_pref && matching.iter().any(|v| v.id == candidate) {
        return candidate;
    }

    let english_matching: Vec<VoicePreset> = matching
        .iter()
        .filter(|v| is_english_voice_preset(v))
        .cloned()
        .collect();
    let pool = if english_matching.is_empty() {
        &matching
    } else {
        &english_matching
    };

    deterministic_pick_voice(agent_peer, pool)
        .map(str::to_string)
        .unwrap_or(candidate)
}

async fn resolve_peer_voice_metadata(
    state: &AppState,
    agent_peer: &str,
    requested_voice: Option<&str>,
) -> ResolvedVoiceMetadata {
    let (catalog_voices, _, _) = fetch_catalog_voices(state).await;
    let voice_id = resolve_message_voice_id_with_catalog(
        state,
        agent_peer,
        requested_voice,
        &catalog_voices,
    );
    let matched = catalog_voices
        .iter()
        .find(|v| v.id == voice_id)
        .or_else(|| {
            catalog_voices
                .iter()
                .find(|v| v.id.eq_ignore_ascii_case(&voice_id))
        });
    let voice_label = matched
        .map(|v| v.label.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let style_hint = matched
        .and_then(|v| v.style_hint.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    ResolvedVoiceMetadata {
        voice_id,
        voice_label,
        style_hint,
    }
}

#[derive(Debug, Default, Deserialize)]
struct ListVoicesQuery {
    #[serde(default)]
    agent_filtered: Option<String>,
}

fn parse_query_bool(raw: Option<&str>) -> bool {
    raw.map(str::trim)
        .is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "true" | "1" | "yes"))
}

async fn build_voices_catalog(state: &AppState, agent_filtered: bool) -> VoicesCatalogResponse {
    let (mut voices, active_model, models) = fetch_catalog_voices(state).await;
    let preferred_voice_provider = effective_preferred_voice_provider(state);

    if agent_filtered && preferred_voice_provider != DEFAULT_PREFERRED_VOICE_PROVIDER {
        let filtered: Vec<VoicePreset> = voices
            .iter()
            .filter(|v| {
                voice_matches_provider_preference(
                    voice_provider_for_id(&v.id),
                    preferred_voice_provider,
                )
            })
            .cloned()
            .collect();
        if !filtered.is_empty() {
            voices = filtered;
        }
    }

    let tts_provider = state
        .tts
        .as_ref()
        .map(|tts| tts.display_name())
        .unwrap_or_else(|| state.config.tts_provider.as_str().to_string());
    let pause_preset = state
        .tts
        .as_ref()
        .is_some_and(|tts| tts.supports_pause_preset())
        .then(|| effective_pause_preset(state).to_string());

    VoicesCatalogResponse {
        voices,
        default_voice: effective_default_voice(state),
        intro_voice: effective_intro_voice(state),
        voice_speeds: effective_voice_speeds(state),
        session_voices: effective_session_voices(state),
        session_speeds: effective_session_speeds(state),
        tts_provider,
        preferred_voice_provider: preferred_voice_provider.to_string(),
        active_model,
        models,
        pause_preset,
    }
}

async fn list_voices_route(
    State(state): State<AppState>,
    Query(query): Query<ListVoicesQuery>,
) -> Json<VoicesCatalogResponse> {
    let agent_filtered = parse_query_bool(query.agent_filtered.as_deref());
    Json(build_voices_catalog(&state, agent_filtered).await)
}

async fn preview_voice_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<VoicePreviewRequest>,
) -> Result<Json<VoicePreviewResponse>, ApiError> {
    check_sec_fetch_site(&headers)?;

    let voice_id = req.voice_id.trim();
    if voice_id.is_empty() {
        return Err(ApiError::bad_request("voice_id must not be empty"));
    }

    let text = req
        .text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_VOICE_PREVIEW_TEXT);

    let requested_speed = match req.speed {
        Some(raw) => Some(validate_tts_speed(raw, "speed")?),
        None => None,
    };

    let Some(ref tts) = state.tts else {
        return Err(ApiError::service_unavailable(
            "TTS provider is disabled on this server",
        ));
    };

    let speed = requested_speed.unwrap_or_else(|| effective_speed_for_voice(&state, voice_id));
    let supports_pause = tts.supports_pause_preset_for_voice(voice_id);
    let validated_pause = match req.pause_preset.as_deref() {
        Some(raw) => Some(normalize_pause_preset(raw).ok_or_else(|| {
            ApiError::bad_request(
                "invalid pause_preset: expected one of off, brisk, balanced, studio",
            )
        })?),
        None => supports_pause.then(|| effective_pause_preset(&state)),
    };
    let effective_pause = if supports_pause {
        validated_pause
    } else {
        None
    };
    let voice_cache_id = format!(
        "{voice_id}{}{}",
        speed_cache_key_suffix(speed),
        effective_pause
            .map(pause_preset_cache_key_suffix)
            .unwrap_or_default(),
    );
    let active_ns = tts.cache_namespace_for_voice(voice_id);
    let requested_model = req
        .model_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let (target_ns, effective_requested_model) = match requested_model {
        Some(model_id) => match tts.model_preview_namespace_for_voice(voice_id, model_id) {
            Some(ns) => (ns, Some(model_id)),
            None => (active_ns.clone(), None),
        },
        None => (active_ns.clone(), None),
    };

    if text == DEFAULT_VOICE_PREVIEW_TEXT
        && (speed - 1.0).abs() < 0.005
        && effective_pause.is_none_or(|p| p == "off")
        && let Some(bundled) = resolve_bundled_voice_preview(
            &state,
            voice_id,
            effective_requested_model,
            &target_ns,
            text,
        )
        .await
    {
        return Ok(Json(bundled));
    }

    let hash = tts_cache_hash(&target_ns, &voice_cache_id, "en", text);
    let audio_url = format!("{API_PREFIX}/audio/{hash}.opus");

    if let Some(cached) = state.store.get_audio(&hash)? {
        return Ok(Json(VoicePreviewResponse {
            voice_id: voice_id.to_string(),
            audio_url,
            duration_ms: cached.duration_ms,
            cached: true,
        }));
    }

    if let Some(model_id) = effective_requested_model
        && target_ns != active_ns
    {
        return Err(ApiError::conflict(format!(
            "Preview for model '{model_id}' is not cached yet. Switch to that model to generate uncached phrases."
        )));
    }

    let synth = tts
        .synthesize(
            text,
            voice_id,
            "en",
            SynthesizeOptions {
                speed,
                pause_preset: effective_pause,
            },
        )
        .await
        .map_err(|err| match err {
            TtsError::ModelMissing(msg) => ApiError::service_unavailable(msg),
            other => ApiError::bad_gateway(format!("TTS preview synthesis failed: {other}")),
        })?;

    state
        .store
        .put_audio(&hash, &synth.content_type, &synth.bytes, synth.duration_ms)?;

    Ok(Json(VoicePreviewResponse {
        voice_id: voice_id.to_string(),
        audio_url,
        duration_ms: synth.duration_ms,
        cached: false,
    }))
}

async fn update_voice_config_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpdateVoiceConfigRequest>,
) -> Result<Json<VoicesCatalogResponse>, ApiError> {
    check_sec_fetch_site(&headers)?;

    let validated_pause_preset = match req.pause_preset.as_deref() {
        Some(raw) => Some(normalize_pause_preset(raw).ok_or_else(|| {
            ApiError::bad_request(
                "invalid pause_preset: expected one of off, brisk, balanced, studio",
            )
        })?),
        None => None,
    };

    let validated_preferred_voice_provider = match req.preferred_voice_provider.as_deref() {
        Some(raw) => Some(normalize_preferred_voice_provider(raw).ok_or_else(|| {
            ApiError::bad_request(
                "invalid preferred_voice_provider: expected one of all, google_chirp, local",
            )
        })?),
        None => None,
    };

    let validated_session_speed = match req.session_speed {
        Some(upd) => {
            let peer = upd.peer.trim().to_string();
            if peer.is_empty() {
                return Err(ApiError::bad_request(
                    "session_speed.peer must not be empty",
                ));
            }
            let speed = match upd.speed {
                Some(raw) => Some(validate_tts_speed(raw, "session_speed.speed")?),
                None => None,
            };
            Some((peer, speed))
        }
        None => None,
    };

    if let Some(raw) = req.default_voice {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("auto")
            || trimmed.eq_ignore_ascii_case("none")
        {
            state.store.set_setting("tts_default_voice", "auto")?;
        } else {
            state.store.set_setting("tts_default_voice", trimmed)?;
        }
    }

    if let Some(raw) = req.intro_voice {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("none")
            || trimmed.eq_ignore_ascii_case("off")
            || trimmed.eq_ignore_ascii_case("false")
        {
            state.store.set_setting("tts_intro_voice", "none")?;
        } else {
            state.store.set_setting("tts_intro_voice", trimmed)?;
        }
    }

    if let Some(upd) = req.voice_speed {
        let id = upd.voice_id.trim();
        if id.is_empty() {
            return Err(ApiError::bad_request("voice_speed.voice_id must not be empty"));
        }
        if !upd.speed.is_finite() {
            return Err(ApiError::bad_request("voice_speed.speed must be finite"));
        }
        let rounded = normalize_voice_speed(upd.speed);
        let mut speeds = effective_voice_speeds(&state);
        if (rounded - 1.0).abs() < 0.005 {
            speeds.remove(id);
        } else {
            speeds.insert(id.to_string(), rounded);
        }
        if speeds.is_empty() {
            state.store.delete_setting("tts_voice_speeds")?;
        } else {
            let json = serde_json::to_string(&speeds).map_err(|e| {
                ApiError::internal(format!("failed serializing voice speeds: {e}"))
            })?;
            state.store.set_setting("tts_voice_speeds", &json)?;
        }
    }

    if let Some(upd) = req.session_voice {
        let peer = upd.peer.trim();
        if peer.is_empty() {
            return Err(ApiError::bad_request(
                "session_voice.peer must not be empty",
            ));
        }
        let mut session_voices = effective_session_voices(&state);
        let should_clear = match upd.voice_id.as_deref().map(str::trim) {
            None | Some("") => true,
            Some(v)
                if v.eq_ignore_ascii_case("auto") || v.eq_ignore_ascii_case("default") =>
            {
                true
            }
            Some(v) => {
                session_voices.insert(peer.to_string(), v.to_string());
                false
            }
        };
        if should_clear {
            session_voices.remove(peer);
        }
        if session_voices.is_empty() {
            state.store.delete_setting("tts_session_voices")?;
        } else {
            let json = serde_json::to_string(&session_voices).map_err(|e| {
                ApiError::internal(format!("failed serializing session voices: {e}"))
            })?;
            state.store.set_setting("tts_session_voices", &json)?;
        }
    }

    if let Some((peer, speed_opt)) = validated_session_speed {
        let mut session_speeds = effective_session_speeds(&state);
        match speed_opt {
            Some(speed) => {
                session_speeds.insert(peer, speed);
            }
            None => {
                session_speeds.remove(&peer);
            }
        }
        if session_speeds.is_empty() {
            state.store.delete_setting(SETTING_TTS_SESSION_SPEEDS)?;
        } else {
            let json = serde_json::to_string(&session_speeds).map_err(|e| {
                ApiError::internal(format!("failed serializing session speeds: {e}"))
            })?;
            state.store.set_setting(SETTING_TTS_SESSION_SPEEDS, &json)?;
        }
    }

    if let Some(raw) = req.model_id {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(ApiError::bad_request("model_id must not be empty"));
        }
        let Some(ref tts) = state.tts else {
            return Err(ApiError::service_unavailable(
                "TTS provider is disabled on this server",
            ));
        };
        tts.set_active_model(trimmed)
            .await
            .map_err(|err| match err {
                TtsError::Config(msg) => ApiError::bad_request(msg),
                TtsError::Upstream { status, body } if (400..500).contains(&status) => {
                    ApiError::bad_request(format!(
                        "TTS model switch rejected ({status}): {body}"
                    ))
                }
                other => ApiError::bad_gateway(format!("TTS model switch failed: {other}")),
            })?;
    }

    if let Some(preset) = validated_pause_preset {
        state.store.set_setting(SETTING_TTS_PAUSE_PRESET, preset)?;
    }

    if let Some(pref) = validated_preferred_voice_provider {
        state.store.set_preferred_voice_provider(pref)?;
    }

    Ok(Json(build_voices_catalog(&state, false).await))
}

#[derive(Debug, Deserialize)]
struct ListMessagesQuery {
    status: Option<String>,
    limit: Option<usize>,
}

async fn list_messages(
    State(state): State<AppState>,
    Query(query): Query<ListMessagesQuery>,
) -> Result<Json<Vec<VoiceMessage>>, ApiError> {
    let status = match query.status.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(
            MessageStatus::from_db(raw.trim())
                .map_err(|e| ApiError::bad_request(e.to_string()))?,
        ),
        _ => None,
    };
    let limit = query.limit.unwrap_or(100);
    let messages = state.store.list_messages(status, limit)?;
    Ok(Json(messages))
}

fn sanitize_message_links(raw_links: Vec<MessageLink>) -> Result<Vec<MessageLink>, ApiError> {
    if raw_links.len() > MAX_MESSAGE_LINKS {
        return Err(ApiError::bad_request(format!(
            "at most {MAX_MESSAGE_LINKS} links are allowed per message"
        )));
    }
    let mut sanitized = Vec::with_capacity(raw_links.len());
    for link in raw_links {
        let url = validate_http_url(&link.url).map_err(|e| ApiError::bad_request(e.to_string()))?;
        let trimmed_label = link.label.trim();
        let label = if trimmed_label.is_empty() {
            derive_link_label(&url)
        } else {
            clamp_link_label(trimmed_label)
        };
        sanitized.push(MessageLink { label, url });
    }
    Ok(sanitized)
}

fn resolve_message_attachment_ids(
    state: &AppState,
    raw_ids: &[String],
) -> Result<Vec<AttachmentRef>, ApiError> {
    if raw_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut seen = HashSet::new();
    let mut deduped = Vec::with_capacity(raw_ids.len());
    for raw in raw_ids {
        let id = raw.trim();
        if !is_valid_attachment_id(id) {
            return Err(ApiError::bad_request(format!(
                "invalid attachment_id '{id}'"
            )));
        }
        if seen.insert(id.to_string()) {
            if deduped.len() >= MAX_MESSAGE_ATTACHMENTS {
                return Err(ApiError::bad_request(format!(
                    "at most {MAX_MESSAGE_ATTACHMENTS} attachments are allowed per message"
                )));
            }
            deduped.push(id.to_string());
        }
    }

    let resolved = state.store.resolve_attachments(&deduped)?;
    if resolved.len() != deduped.len() {
        let found: HashSet<&str> = resolved.iter().map(|a| a.id.as_str()).collect();
        let missing = deduped
            .iter()
            .find(|id| !found.contains(id.as_str()))
            .map(String::as_str)
            .unwrap_or("unknown");
        return Err(ApiError::bad_request(format!(
            "unknown attachment_id '{missing}'"
        )));
    }
    Ok(resolved)
}

async fn create_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateMessageRequest>,
) -> Result<(StatusCode, Json<CreateMessageResponse>), ApiError> {
    check_bearer_auth(&headers, state.config.token.as_deref())?;

    if req.spoken_text.trim().is_empty() {
        return Err(ApiError::bad_request("spoken_text must not be empty"));
    }
    if req.agent_peer.trim().is_empty() {
        return Err(ApiError::bad_request("agent_peer must not be empty"));
    }
    if req.host.trim().is_empty() {
        return Err(ApiError::bad_request("host must not be empty"));
    }
    if req.project.trim().is_empty() {
        return Err(ApiError::bad_request("project must not be empty"));
    }
    let links = sanitize_message_links(req.links)?;
    let attachments = resolve_message_attachment_ids(&state, &req.attachment_ids)?;
    let requested_speed = match req.speed {
        Some(raw) => {
            if !raw.is_finite() {
                return Err(ApiError::bad_request("speed must be finite"));
            }
            Some(normalize_voice_speed(raw))
        }
        None => None,
    };

    let agent_peer = req.agent_peer.trim().to_string();
    let req_nickname = sanitize_nickname(req.nickname.as_deref());
    if let Some(ref explicit_name) = req_nickname {
        apply_agent_self_rename(&state, &agent_peer, explicit_name, true)?;
    }

    let friendly_names_enabled = effective_friendly_names_enabled(&state);
    let stored_session_nickname = state
        .store
        .get_session(&agent_peer)?
        .and_then(|s| sanitize_nickname(s.nickname.as_deref()));

    let sender_nickname = resolve_sender_nickname(
        &state,
        &agent_peer,
        req_nickname.as_deref(),
        stored_session_nickname,
        friendly_names_enabled,
    );

    let resolved_voice =
        resolve_peer_voice_metadata(&state, &agent_peer, req.voice_id.as_deref()).await;
    let voice_id = resolved_voice.voice_id.clone();

    let lang = if req.lang.trim().is_empty() {
        "en".to_string()
    } else {
        req.lang.trim().to_string()
    };

    let mut audio_hash: Option<String> = None;
    let mut audio_url: Option<String> = None;
    let mut duration_ms: Option<u64> = None;
    let mut intro_audio_url: Option<String> = None;
    let mut intro_duration_ms: Option<u64> = None;
    let mut tts_warning: Option<String> = None;

    struct PendingBodyTts {
        tts: Arc<dyn TtsProvider>,
        body_text: String,
        voice_id: String,
        lang: String,
        body_speed: f32,
        pause_preset: Option<&'static str>,
        body_cache_voice: String,
        body_hash: String,
        lead_in_ms: u32,
    }
    let mut pending_body_tts: Option<PendingBodyTts> = None;

    if let Some(ref tts) = state.tts {
        let body_text = req.spoken_text.trim();
        let lead_in_ms = state.config.lead_in_ms;
        let pause_preset = tts
            .supports_pause_preset_for_voice(&voice_id)
            .then(|| effective_pause_preset(&state));
        let body_speed = effective_session_speed(&state, &agent_peer)
            .or(requested_speed)
            .unwrap_or_else(|| effective_speed_for_voice(&state, &voice_id));
        let body_cache_voice = format!(
            "{voice_id}{}{}",
            speed_cache_key_suffix(body_speed),
            pause_preset
                .map(pause_preset_cache_key_suffix)
                .unwrap_or_default(),
        );
        let intro_spec = effective_intro_voice(&state).and_then(|intro_voice| {
            let sender = if friendly_names_enabled {
                sender_nickname.clone().or_else(|| {
                    spoken_sender_name(
                        &req.project,
                        req.session_title.as_deref(),
                        &req.agent_peer,
                    )
                })
            } else {
                spoken_sender_name(
                    &req.project,
                    req.session_title.as_deref(),
                    &req.agent_peer,
                )
            }?;
            let intro_speed = effective_speed_for_voice(&state, &intro_voice);
            Some((
                intro_voice,
                intro_speed,
                format!("New message from {sender}."),
            ))
        });

        if let Some((intro_voice, intro_speed, intro_text)) = intro_spec {
            match get_or_synthesize_intro_clip(
                &state,
                tts.as_ref(),
                &intro_voice,
                intro_speed,
                &intro_text,
                lead_in_ms,
            )
            .await
            {
                Ok((url, dur)) => {
                    intro_audio_url = Some(url);
                    intro_duration_ms = Some(dur);
                }
                Err(err) => {
                    warn!(
                        provider = %tts.display_name(),
                        voice = %intro_voice,
                        error = %err,
                        "intro TTS synthesis failed; continuing without intro audio"
                    );
                    tts_warning = Some(err);
                }
            }
        }

        let body_lead_in_ms = if intro_audio_url.is_some() { 0 } else { lead_in_ms };
        let body_hash_voice = if body_lead_in_ms > 0 {
            format!("{body_cache_voice}+lead{body_lead_in_ms}")
        } else {
            body_cache_voice.clone()
        };
        let cache_ns = tts.cache_namespace_for_voice(&voice_id);
        let body_hash = tts_cache_hash(&cache_ns, &body_hash_voice, &lang, body_text);

        if let Ok(Some(cached)) = state.store.get_audio(&body_hash) {
            audio_hash = Some(body_hash.clone());
            audio_url = Some(format!("{API_PREFIX}/audio/{body_hash}.opus"));
            duration_ms = Some(cached.duration_ms);
        } else {
            pending_body_tts = Some(PendingBodyTts {
                tts: Arc::clone(tts),
                body_text: body_text.to_string(),
                voice_id: voice_id.clone(),
                lang: lang.clone(),
                body_speed,
                pause_preset,
                body_cache_voice,
                body_hash,
                lead_in_ms: body_lead_in_ms,
            });
        }
    }

    let message = VoiceMessage {
        id: new_message_id(),
        mode: req.mode,
        status: MessageStatus::Waiting,
        agent_peer,
        harness: req.harness,
        host: req.host.trim().to_string(),
        project: req.project.trim().to_string(),
        session_title: req.session_title,
        sender_nickname,
        spoken_text: req.spoken_text.trim().to_string(),
        lang,
        voice_id,
        choices: req.choices,
        links,
        attachments,
        audio_hash,
        audio_url,
        duration_ms,
        intro_audio_url,
        intro_duration_ms,
        reply_text: None,
        reply_via: None,
        reply_attachments: Vec::new(),
        created_at: Utc::now(),
        replied_at: None,
    };

    state.store.insert_message(&message)?;
    let unread_count = state.store.count_waiting()?;

    state.broadcast(StreamEvent::MessageCreated {
        message: message.clone(),
        unread_count,
    });

    if message.mode == MessageMode::Ask {
        let push = state.push.clone();
        let store = state.store.clone();
        let msg_for_push = message.clone();
        tokio::spawn(async move {
            push.notify_message(&store, &msg_for_push).await;
        });
    }

    if let Some(job) = pending_body_tts {
        let state_bg = state.clone();
        let msg_id = message.id.clone();
        tokio::spawn(async move {
            synthesize_body_audio_background(
                state_bg,
                job.tts,
                msg_id,
                job.body_text,
                job.voice_id,
                job.lang,
                job.body_speed,
                job.pause_preset,
                job.body_cache_voice,
                job.body_hash,
                job.lead_in_ms,
            )
            .await;
        });
    }

    Ok((
        StatusCode::CREATED,
        Json(CreateMessageResponse {
            message,
            tts_warning,
            assigned_voice: Some(resolved_voice.voice_id),
            voice_label: resolved_voice.voice_label,
            voice_style_hint: resolved_voice.style_hint,
        }),
    ))
}

async fn get_or_synthesize_intro_clip(
    state: &AppState,
    tts: &dyn TtsProvider,
    intro_voice: &str,
    intro_speed: f32,
    intro_text: &str,
    lead_in_ms: u32,
) -> Result<(String, u64), String> {
    let base_voice = format!("{intro_voice}{}", speed_cache_key_suffix(intro_speed));
    let padded_voice = if lead_in_ms > 0 {
        format!("{base_voice}+lead{lead_in_ms}")
    } else {
        base_voice.clone()
    };
    let cache_ns = tts.cache_namespace_for_voice(intro_voice);
    let padded_hash = tts_cache_hash(&cache_ns, &padded_voice, "en", intro_text);

    if let Ok(Some(cached)) = state.store.get_audio(&padded_hash) {
        return Ok((
            format!("{API_PREFIX}/audio/{padded_hash}.opus"),
            cached.duration_ms,
        ));
    }

    let synth = tts
        .synthesize(
            intro_text,
            intro_voice,
            "en",
            SynthesizeOptions {
                speed: intro_speed,
                pause_preset: None,
            },
        )
        .await
        .map_err(|err| err.to_string())?;

    let (stored_hash, content_type, bytes, duration_ms) = if lead_in_ms > 0 {
        match prepend_silence_to_audio(&synth.bytes, lead_in_ms).await {
            Ok(padded_bytes) => (
                padded_hash,
                "audio/ogg".to_string(),
                padded_bytes,
                synth.duration_ms + lead_in_ms as u64,
            ),
            Err(err) => {
                warn!(
                    error = %err,
                    "failed prepending lead-in silence to intro; caching raw intro"
                );
                let raw_hash = tts_cache_hash(&cache_ns, &base_voice, "en", intro_text);
                (raw_hash, synth.content_type, synth.bytes, synth.duration_ms)
            }
        }
    } else {
        (padded_hash, synth.content_type, synth.bytes, synth.duration_ms)
    };

    state
        .store
        .put_audio(&stored_hash, &content_type, &bytes, duration_ms)
        .map_err(|err| format!("intro audio cache error: {err}"))?;

    Ok((format!("{API_PREFIX}/audio/{stored_hash}.opus"), duration_ms))
}

#[allow(clippy::too_many_arguments)]
async fn synthesize_body_audio_background(
    state: AppState,
    tts: Arc<dyn TtsProvider>,
    msg_id: String,
    body_text: String,
    voice_id: String,
    lang: String,
    body_speed: f32,
    pause_preset: Option<&'static str>,
    body_cache_voice: String,
    body_hash: String,
    lead_in_ms: u32,
) {
    match tts
        .synthesize(
            &body_text,
            &voice_id,
            &lang,
            SynthesizeOptions {
                speed: body_speed,
                pause_preset,
            },
        )
        .await
    {
        Ok(synth) => {
            let (final_hash, content_type, bytes, total_dur) = if lead_in_ms > 0 {
                match prepend_silence_to_audio(&synth.bytes, lead_in_ms).await {
                    Ok(padded_bytes) => (
                        body_hash,
                        "audio/ogg".to_string(),
                        padded_bytes,
                        synth.duration_ms + lead_in_ms as u64,
                    ),
                    Err(err) => {
                        warn!(
                            id = %msg_id,
                            error = %err,
                            "failed prepending lead-in silence; serving raw body audio"
                        );
                        let cache_ns = tts.cache_namespace_for_voice(&voice_id);
                        let raw_hash =
                            tts_cache_hash(&cache_ns, &body_cache_voice, &lang, &body_text);
                        (raw_hash, synth.content_type, synth.bytes, synth.duration_ms)
                    }
                }
            } else {
                (body_hash, synth.content_type, synth.bytes, synth.duration_ms)
            };

            if let Err(err) = state
                .store
                .put_audio(&final_hash, &content_type, &bytes, total_dur)
            {
                warn!(id = %msg_id, error = %err, "failed caching synthesized body audio");
                state.broadcast(StreamEvent::MessageAudioReady {
                    id: msg_id,
                    audio_url: None,
                    duration_ms: None,
                    error: Some(format!("audio cache error: {err}")),
                });
                return;
            }

            let url = format!("{API_PREFIX}/audio/{final_hash}.opus");
            if let Err(err) = state
                .store
                .set_message_audio(&msg_id, &final_hash, &url, total_dur)
            {
                warn!(id = %msg_id, error = %err, "failed persisting body audio on message");
            }

            state.broadcast(StreamEvent::MessageAudioReady {
                id: msg_id,
                audio_url: Some(url),
                duration_ms: Some(total_dur),
                error: None,
            });
        }
        Err(err) => {
            warn!(
                id = %msg_id,
                provider = %tts.display_name(),
                error = %err,
                "background body TTS synthesis failed"
            );
            state.broadcast(StreamEvent::MessageAudioReady {
                id: msg_id,
                audio_url: None,
                duration_ms: None,
                error: Some(err.to_string()),
            });
        }
    }
}

async fn get_message(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<VoiceMessage>, ApiError> {
    let msg = state
        .store
        .get_message(&id)?
        .ok_or_else(|| ApiError::not_found(format!("message {id} not found")))?;
    Ok(Json(msg))
}

#[derive(Debug, Deserialize)]
struct WaitQuery {
    timeout: Option<String>,
}

fn parse_wait_timeout(raw: Option<&str>) -> Result<Duration, ApiError> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Duration::from_secs(DEFAULT_WAIT_SECS));
    };
    let dur = if let Ok(secs) = s.parse::<u64>() {
        Duration::from_secs(secs)
    } else {
        parse_duration(s).map_err(|e| ApiError::bad_request(e.to_string()))?
    };
    Ok(dur.min(Duration::from_secs(MAX_WAIT_SECS)))
}

fn message_to_wait_response(msg: &VoiceMessage, timed_out: bool) -> WaitResponse {
    WaitResponse {
        id: msg.id.clone(),
        status: msg.status,
        reply: msg.reply_text.clone(),
        via: msg.reply_via,
        reply_attachments: msg.reply_attachments.clone(),
        replied_at: msg.replied_at,
        timed_out,
    }
}

async fn wait_for_message(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<WaitQuery>,
) -> Result<Json<WaitResponse>, ApiError> {
    let wait_dur = parse_wait_timeout(query.timeout.as_deref())?;

    // Subscribe BEFORE checking DB so no reply event can race between check and listen
    let mut rx = state.events_tx.subscribe();

    let msg = state
        .store
        .get_message(&id)?
        .ok_or_else(|| ApiError::not_found(format!("message {id} not found")))?;

    if msg.status != MessageStatus::Waiting {
        return Ok(Json(message_to_wait_response(&msg, false)));
    }

    if wait_dur.is_zero() {
        return Ok(Json(message_to_wait_response(&msg, true)));
    }

    let deadline = Instant::now() + wait_dur;
    loop {
        match timeout_at(deadline, rx.recv()).await {
            Ok(Ok(StreamEvent::MessageReplied { message, .. })) if message.id == id => {
                return Ok(Json(message_to_wait_response(&message, false)));
            }
            Ok(Ok(StreamEvent::MessageDismissed { id: dismissed_id, .. }))
                if dismissed_id == id =>
            {
                let updated = state
                    .store
                    .get_message(&id)?
                    .ok_or_else(|| ApiError::not_found(format!("message {id} not found")))?;
                return Ok(Json(message_to_wait_response(&updated, false)));
            }
            Ok(Ok(StreamEvent::QueueSnapshot { .. })) => {
                let current = state
                    .store
                    .get_message(&id)?
                    .ok_or_else(|| ApiError::not_found(format!("message {id} not found")))?;
                if current.status != MessageStatus::Waiting {
                    return Ok(Json(message_to_wait_response(&current, false)));
                }
            }
            Ok(Ok(_)) => continue,
            Ok(Err(RecvError::Lagged(_))) => {
                let current = state
                    .store
                    .get_message(&id)?
                    .ok_or_else(|| ApiError::not_found(format!("message {id} not found")))?;
                if current.status != MessageStatus::Waiting {
                    return Ok(Json(message_to_wait_response(&current, false)));
                }
            }
            Ok(Err(RecvError::Closed)) => {
                let current = state
                    .store
                    .get_message(&id)?
                    .ok_or_else(|| ApiError::not_found(format!("message {id} not found")))?;
                return Ok(Json(message_to_wait_response(
                    &current,
                    current.status == MessageStatus::Waiting,
                )));
            }
            Err(_) => {
                // Timed out — check DB one final time
                let current = state
                    .store
                    .get_message(&id)?
                    .ok_or_else(|| ApiError::not_found(format!("message {id} not found")))?;
                let timed_out = current.status == MessageStatus::Waiting;
                return Ok(Json(message_to_wait_response(&current, timed_out)));
            }
        }
    }
}

async fn reply_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<ReplyRequest>,
) -> Result<Json<ReplyResponse>, ApiError> {
    check_sec_fetch_site(&headers)?;

    let reply_attachments = state.store.resolve_attachments(&req.attachment_ids)?;
    let text = req.text.trim();
    if text.is_empty() && reply_attachments.is_empty() {
        return Err(ApiError::bad_request("reply text must not be empty"));
    }

    if let Some(dev) = req.device_id.as_deref() {
        state.record_device_activity(dev);
    }

    let message = state
        .store
        .mark_replied(&id, text, req.via, &reply_attachments)?;
    let unread_count = state.store.count_waiting()?;

    tracing::info!(
        msg_id = %message.id,
        peer = %message.agent_peer,
        via = req.via.as_str(),
        text_len = text.len(),
        "reply recorded"
    );

    // Forward replies on fire-and-forget notifications to the sending agent's dispatch queue
    // (or local agent-bus peer) so listening agents receive follow-up instructions immediately.
    if message.mode == MessageMode::Notify {
        forward_notify_reply(&state, &message, text, req.device_id.as_deref()).await;
    }

    state.broadcast(StreamEvent::MessageReplied {
        message: message.clone(),
        unread_count,
    });

    Ok(Json(ReplyResponse { message }))
}

async fn forward_notify_reply(
    state: &AppState,
    message: &VoiceMessage,
    reply_text: &str,
    device_id: Option<&str>,
) {
    let peer = message.agent_peer.trim();
    if peer.is_empty() {
        return;
    }
    let snippet: String = message.spoken_text.chars().take(72).collect();
    let dispatch_text = if message.spoken_text.chars().count() > 72 {
        format!("[Reply to \"{snippet}…\"] {reply_text}")
    } else {
        format!("[Reply to \"{snippet}\"] {reply_text}")
    };

    let (sessions, bus_sessions) = load_merged_sessions_with_bus(state, false)
        .await
        .unwrap_or_default();
    let target_source = sessions
        .iter()
        .find(|s| s.peer == peer)
        .map(|s| s.source)
        .unwrap_or(SessionSource::Voxloop);

    let should_use_agent_bus = state.enable_agent_bus
        && (target_source == SessionSource::AgentBus
            || (!state.is_session_listening(peer)
                && find_agent_bus_peer(peer, &bus_sessions).is_some()));

    if should_use_agent_bus {
        let bus_body = format_dispatch_body_for_agent_bus(
            &state.config.attachments_dir(),
            &dispatch_text,
            &message.reply_attachments,
        );
        if let Err(err) = send_via_agent_bus(peer, &bus_body).await {
            warn!(
                peer = %peer,
                error = %err,
                "failed forwarding notification reply via agent-bus; falling back to voxloop queue"
            );
        } else {
            return;
        }
    }

    if let Err(err) = state.store.insert_dispatch(
        None,
        peer,
        SessionSource::Voxloop,
        Some(&message.project),
        message.session_title.as_deref(),
        &dispatch_text,
        device_id,
        false,
        &message.reply_attachments,
    ) {
        warn!(peer = %peer, error = %err, "failed queuing notification reply dispatch");
        return;
    }
    state.notify_dispatch(peer);
}

async fn dismiss_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<VoiceMessage>, ApiError> {
    check_sec_fetch_site(&headers)?;

    let message = state.store.mark_dismissed(&id)?;
    let unread_count = state.store.count_waiting()?;

    state.broadcast(StreamEvent::MessageDismissed {
        id: message.id.clone(),
        unread_count,
    });

    Ok(Json(message))
}

fn prune_stale_devices_best_effort(state: &AppState) {
    let online = state.online_device_ids();
    if let Err(err) = state.store.prune_stale_devices(
        Utc::now(),
        OFFLINE_WEB_DEVICE_TTL_SECS,
        OFFLINE_DEVICE_TTL_SECS,
        &online,
    ) {
        warn!(error = %err, "failed to prune stale devices");
    }
}

fn build_queue_snapshot(state: &AppState) -> Result<StreamEvent, ApiError> {
    prune_stale_devices_best_effort(state);
    let messages = state.store.list_messages(None, 100)?;
    let dispatches = state.store.list_recent_dispatches(20)?;
    let devices = state.hydrate_and_sort_devices(state.store.list_devices()?);
    let active_speaker_device_id = state.store.active_speaker_device_id()?;
    let unread_count = state.store.count_waiting()?;

    Ok(StreamEvent::QueueSnapshot {
        messages,
        dispatches,
        devices,
        active_speaker_device_id,
        unread_count,
    })
}

async fn mark_all_messages_read(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<MarkAllReadResponse>, ApiError> {
    check_sec_fetch_site(&headers)?;

    let dismissed_count = state.store.mark_all_read()?;
    let snapshot = build_queue_snapshot(&state)?;
    let unread_count = match &snapshot {
        StreamEvent::QueueSnapshot { unread_count, .. } => *unread_count,
        _ => state.store.count_waiting()?,
    };
    state.broadcast(snapshot);

    Ok(Json(MarkAllReadResponse {
        dismissed_count,
        unread_count,
    }))
}

#[derive(Debug, Default, Deserialize)]
struct TranscribeQuery {
    #[serde(default)]
    strip_fillers: bool,
    #[serde(default)]
    verify_speaker: Option<bool>,
    #[serde(default)]
    is_ptt: Option<bool>,
}

const MIN_ENROLL_DURATION_MS: u64 = 400;

async fn extract_audio_multipart(multipart: &mut Multipart) -> Result<Vec<u8>, ApiError> {
    let mut audio_bytes: Option<Vec<u8>> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("invalid multipart payload: {e}")))?
    {
        let name = field.name().unwrap_or_default().to_string();
        if name == "audio" || name == "file" || audio_bytes.is_none() {
            let bytes = field
                .bytes()
                .await
                .map_err(|e| ApiError::bad_request(format!("failed reading audio part: {e}")))?;
            if !bytes.is_empty() {
                audio_bytes = Some(bytes.to_vec());
                if name == "audio" || name == "file" {
                    break;
                }
            }
        }
    }

    audio_bytes.ok_or_else(|| {
        ApiError::bad_request("multipart form must include an 'audio' or 'file' field")
    })
}

fn map_stt_error(err: SttError) -> ApiError {
    match err {
        SttError::ModelMissing(msg) => ApiError::service_unavailable(msg),
        SttError::Decode(msg) => ApiError::bad_request(msg),
        SttError::Inference(msg) => ApiError::internal(msg),
    }
}

fn map_speaker_error(err: String) -> ApiError {
    if err.contains("downloading speaker verification model") {
        ApiError::service_unavailable(err)
    } else if err.contains("too short") {
        ApiError::bad_request(err)
    } else {
        ApiError::internal(err)
    }
}

async fn get_speaker_status(
    State(state): State<AppState>,
) -> Result<Json<SpeakerProfileStatus>, ApiError> {
    let profile = state.store.get_speaker_profile()?;
    Ok(Json(profile.to_status(state.speaker.is_model_present())))
}

async fn update_speaker_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpdateSpeakerSettingsRequest>,
) -> Result<Json<SpeakerProfileStatus>, ApiError> {
    check_sec_fetch_site(&headers)?;

    if let Some(threshold) = req.threshold
        && !threshold.is_finite()
    {
        return Err(ApiError::bad_request("threshold must be finite"));
    }

    let profile = state.store.update_speaker_settings(&req)?;
    Ok(Json(profile.to_status(state.speaker.is_model_present())))
}

async fn enroll_speaker_sample(
    State(state): State<AppState>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Json<SpeakerEnrollResponse>, ApiError> {
    check_sec_fetch_site(&headers)?;

    let bytes = extract_audio_multipart(&mut multipart).await?;
    let pcm = decode_audio_to_pcm16k(&bytes)
        .await
        .map_err(map_stt_error)?;
    let sample_duration_ms = clip_duration_ms(pcm.len());

    if sample_duration_ms < MIN_ENROLL_DURATION_MS {
        return Err(ApiError::bad_request(format!(
            "voice sample too short ({sample_duration_ms} ms; minimum {MIN_ENROLL_DURATION_MS} ms)"
        )));
    }
    if rms_energy(&pcm) < SILENCE_RMS_FLOOR {
        return Err(ApiError::bad_request(
            "voice sample is silent or too quiet; please speak closer to the microphone",
        ));
    }

    let emb_result = state
        .speaker
        .embed_pcm16k(Arc::new(pcm))
        .await
        .map_err(map_speaker_error)?;

    let profile = state.store.add_speaker_sample(emb_result.embedding)?;
    Ok(Json(SpeakerEnrollResponse {
        status: profile.to_status(state.speaker.is_model_present()),
        sample_duration_ms,
    }))
}

async fn verify_speaker_sample(
    State(state): State<AppState>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Json<SpeakerVerifyResponse>, ApiError> {
    check_sec_fetch_site(&headers)?;

    let bytes = extract_audio_multipart(&mut multipart).await?;
    let pcm = decode_audio_to_pcm16k(&bytes)
        .await
        .map_err(map_stt_error)?;
    let duration_ms = clip_duration_ms(pcm.len());

    let profile = state.store.get_speaker_profile()?;
    let Some(ref centroid) = profile.centroid else {
        return Ok(Json(SpeakerVerifyResponse {
            verified: false,
            score: 0.0,
            threshold: profile.threshold,
            enrolled: false,
            duration_ms,
        }));
    };

    if pcm.len() < MIN_EMBED_SAMPLES || rms_energy(&pcm) < SILENCE_RMS_FLOOR {
        return Err(ApiError::bad_request(
            "audio clip is too short or silent for speaker verification",
        ));
    }

    let emb_result = state
        .speaker
        .embed_pcm16k(Arc::new(pcm))
        .await
        .map_err(map_speaker_error)?;
    let score = score_against_profile(&emb_result.embedding, centroid, &profile.samples);
    let effective_threshold = effective_speaker_threshold(profile.threshold, emb_result.speech_ms);

    Ok(Json(SpeakerVerifyResponse {
        verified: score >= effective_threshold,
        score,
        threshold: effective_threshold,
        enrolled: true,
        duration_ms,
    }))
}

async fn delete_speaker_profile(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<SpeakerProfileStatus>, ApiError> {
    check_sec_fetch_site(&headers)?;

    let profile = state.store.clear_speaker_profile()?;
    Ok(Json(profile.to_status(state.speaker.is_model_present())))
}

async fn get_dictionary_route(
    State(state): State<AppState>,
) -> Result<Json<DictionaryResponse>, ApiError> {
    let config = state.store.get_dictionary_config()?;
    Ok(Json(DictionaryResponse {
        config,
        builtin_entries: builtin_dev_dictionary_entries(),
    }))
}

async fn update_dictionary_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpdateDictionaryRequest>,
) -> Result<Json<DictionaryResponse>, ApiError> {
    check_sec_fetch_site(&headers)?;

    let mut config = state.store.get_dictionary_config()?;
    if let Some(enabled) = req.enabled {
        config.enabled = enabled;
    }
    if let Some(use_builtin_dev_terms) = req.use_builtin_dev_terms {
        config.use_builtin_dev_terms = use_builtin_dev_terms;
    }
    if let Some(entries) = req.entries {
        config.entries = validate_dictionary_entries(entries).map_err(ApiError::bad_request)?;
    }

    state.store.set_dictionary_config(&config)?;
    Ok(Json(DictionaryResponse {
        config,
        builtin_entries: builtin_dev_dictionary_entries(),
    }))
}

fn collect_session_stt_terms(state: &AppState) -> Vec<String> {
    let mut terms = Vec::new();

    for nickname in effective_session_nicknames(state).into_values() {
        terms.push(nickname);
    }

    if let Ok(sessions) = state.store.list_recent_sessions(SESSION_MAX_AGE_SECS) {
        for session in sessions {
            if let Some(nick) = session.nickname {
                terms.push(nick);
            }
            if let Some(title) = session.title {
                terms.push(title);
            }
            if !session.project.trim().is_empty() {
                terms.push(session.project);
            }
        }
    }

    terms
}

fn preview_transcribe_text(
    raw_text: &str,
    language: Option<&str>,
    strip_fillers: bool,
    dict_config: &voxloop_core::DictionaryConfig,
) -> String {
    let mut text = raw_text.to_string();
    if strip_fillers {
        text = strip_filler_words(&text, language);
    }
    apply_dictionary(&text, dict_config)
}

fn has_multiple_sentences(input: &str) -> bool {
    let trimmed = input.trim();
    for (idx, ch) in trimmed.char_indices() {
        let is_break = matches!(ch, '\n' | '!' | '?')
            || (ch == '.' && {
                let next = idx + 1;
                next == trimmed.len() || trimmed[next..].starts_with(char::is_whitespace)
            });
        if is_break {
            let rest = &trimmed[idx + ch.len_utf8()..];
            if rest.chars().any(char::is_alphanumeric) {
                return true;
            }
        }
    }
    false
}

fn is_switch_sep(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, ',' | ':' | '-')
}

fn is_leading_filler_sep(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, ',' | ':' | ';' | '—' | '–' | '-' | '.' | '!')
}

fn consume_word<'a>(input: &'a str, word: &str) -> Option<&'a str> {
    if input.len() < word.len() {
        return None;
    }
    let head = input.get(..word.len())?;
    if !head.eq_ignore_ascii_case(word) {
        return None;
    }
    Some(&input[word.len()..])
}

fn consume_word_then_sep<'a>(input: &'a str, word: &str, is_sep: fn(char) -> bool) -> Option<&'a str> {
    let after_word = consume_word(input, word)?;
    let first = after_word.chars().next()?;
    if !is_sep(first) {
        return None;
    }
    Some(after_word.trim_start_matches(is_sep))
}

fn strip_switch_leading_fillers(mut text: &str) -> &str {
    for _ in 0..4 {
        let trimmed = text.trim_start();
        let next = ["ok", "okay", "alright", "hey"]
            .into_iter()
            .find_map(|prefix| {
                let after_prefix = consume_word_then_sep(trimmed, prefix, is_leading_filler_sep)?;
                consume_voxloop_wake(after_prefix)
            })
            .or_else(|| consume_voxloop_wake(trimmed))
            .or_else(|| {
                ["ok", "okay", "alright", "hey", "please"]
                    .into_iter()
                    .find_map(|prefix| {
                        consume_word_then_sep(trimmed, prefix, is_leading_filler_sep)
                    })
            });
        match next {
            Some(rest) if rest.len() < trimmed.len() => text = rest,
            _ => break,
        }
    }
    text.trim()
}

fn consume_voxloop_wake(input: &str) -> Option<&str> {
    if let Some(rest) = consume_word_then_sep(input, "voxloop", is_leading_filler_sep) {
        return Some(rest);
    }
    let after_vox = consume_word(input, "vox")?;
    let trimmed = after_vox.trim_start();
    if trimmed.len() == after_vox.len() {
        return None;
    }
    consume_word_then_sep(trimmed, "loop", is_leading_filler_sep)
}

fn parse_short_switch_chat_command(transcript: &str) -> Option<String> {
    let text = strip_switch_leading_fillers(transcript);
    if text.is_empty() {
        return None;
    }

    let after_verb = if let Some(rest) = consume_word_then_sep(text, "switch", is_switch_sep) {
        consume_word_then_sep(rest, "to", is_switch_sep).unwrap_or(rest)
    } else if let Some(rest) = consume_word_then_sep(text, "open", is_switch_sep)
        .or_else(|| consume_word_then_sep(text, "show", is_switch_sep))
    {
        rest
    } else if let Some(after_go) = consume_word_then_sep(text, "go", is_switch_sep) {
        consume_word_then_sep(after_go, "to", is_switch_sep)?
    } else {
        return None;
    };

    let after_article = consume_word_then_sep(after_verb, "the", is_switch_sep).unwrap_or(after_verb);

    let after_noun = ["chat", "thread", "tab", "session"]
        .into_iter()
        .find_map(|noun| consume_word_then_sep(after_article, noun, is_switch_sep))?;

    let after_prep = ["to", "with", "for"]
        .into_iter()
        .find_map(|prep| consume_word_then_sep(after_noun, prep, is_switch_sep))
        .unwrap_or(after_noun);

    let mut target = after_prep.trim();
    target = target
        .trim_end_matches(|c: char| {
            c.is_whitespace() || matches!(c, '.' | '?' | '!' | ',' | ';' | ':' | '"' | '\'' | '”' | '’')
        })
        .trim();

    if let Some(start) = target.len().checked_sub(6)
        && let Some(tail) = target.get(start..)
        && tail.eq_ignore_ascii_case("please")
        && let Some(before_please) = target.get(..start)
    {
        let trimmed_before = before_please.trim_end();
        if trimmed_before.len() < before_please.len() || trimmed_before.ends_with(',') {
            target = trimmed_before.trim_end_matches(',').trim();
        }
    }

    target = target
        .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ':' | ',' | '-'))
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '“' | '‘' | '”' | '’'))
        .trim();

    if target.is_empty()
        || ["to", "with", "for", "the", "a", "an", "please"]
            .iter()
            .any(|filler| target.eq_ignore_ascii_case(filler))
        || has_multiple_sentences(target)
    {
        return None;
    }

    let word_count = target.split_whitespace().count();
    if word_count == 0 || word_count > SHORT_CLIP_SWITCH_MAX_TARGET_WORDS {
        return None;
    }

    Some(target.to_string())
}

fn count_alnum_words(input: &str) -> usize {
    let mut count = 0usize;
    let mut in_word = false;
    for ch in input.chars() {
        if ch.is_alphanumeric() {
            if !in_word {
                count += 1;
                in_word = true;
            }
        } else {
            in_word = false;
        }
    }
    count
}

fn is_pure_chat_switch_utterance(
    transcript: &str,
    sessions: &[RoutableSession],
    now: DateTime<Utc>,
) -> bool {
    let trimmed = transcript.trim();
    if trimmed.is_empty() || has_multiple_sentences(trimmed) {
        return false;
    }

    if parse_short_switch_chat_command(trimmed).is_some() {
        return true;
    }

    if sessions.is_empty() {
        return false;
    }

    let word_count = count_alnum_words(trimmed);
    if word_count == 0 || word_count > SHORT_CLIP_BARE_ADDRESS_MAX_WORDS {
        return false;
    }

    let matched = match_dispatch_at(trimmed, sessions, now);
    if matched.matched.is_none() || !matched.explicit_address {
        return false;
    }
    if !matched.cleaned_body.trim().is_empty() {
        return false;
    }
    let routed_by = matched.routed_by.as_deref().map(str::trim).unwrap_or("none");
    !UNADDRESSED_FALLBACK_ROUTES
        .iter()
        .any(|fallback| fallback.eq_ignore_ascii_case(routed_by))
}

/// Allows short voice clips (`<= 2.2s`) with borderline CAM++ speaker scores
/// (`score >= (threshold - 0.14).max(0.32)`) to proceed ONLY when the transcript is a
/// pure, non-destructive chat-switch utterance (explicit short switch command or a
/// bare session name explicitly matching a live session with an empty message body).
pub fn should_allow_short_clip_chat_switch_grace(
    duration_ms: u64,
    score: f32,
    threshold: f32,
    transcript: &str,
    sessions: &[RoutableSession],
    now: DateTime<Utc>,
) -> bool {
    if duration_ms > SHORT_CLIP_SPEAKER_GRACE_MAX_DURATION_MS {
        return false;
    }
    let min_score =
        (threshold - SHORT_CLIP_SPEAKER_GRACE_MARGIN).max(SHORT_CLIP_SPEAKER_GRACE_FLOOR);
    if score < min_score {
        return false;
    }
    is_pure_chat_switch_utterance(transcript, sessions, now)
}

async fn transcribe_audio(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TranscribeQuery>,
    mut multipart: Multipart,
) -> Result<Json<TranscribeResponse>, ApiError> {
    check_sec_fetch_site(&headers)?;

    let bytes = extract_audio_multipart(&mut multipart).await?;
    let pcm = decode_audio_to_pcm16k(&bytes)
        .await
        .map_err(map_stt_error)?;
    let duration_ms = clip_duration_ms(pcm.len());
    let rms = rms_energy(&pcm);
    let is_ptt = query.is_ptt.unwrap_or(false);

    if !passes_speech_gate(&pcm) {
        tracing::info!(
            duration_ms,
            rms,
            bytes = bytes.len(),
            is_ptt,
            "transcribe skipped by speech gate"
        );
        return Ok(Json(TranscribeResponse {
            text: String::new(),
            raw_text: None,
            language: None,
            duration_ms,
            inference_ms: 0,
            speaker_verified: None,
            speaker_score: None,
            speaker_rejected: None,
        }));
    }

    let dict_config = state.store.get_dictionary_config()?;
    let session_terms = collect_session_stt_terms(&state);
    let stt_prompt = build_stt_prompt(&dict_config, &session_terms);

    let profile = state.store.get_speaker_profile()?;
    let should_verify = profile.enabled
        && profile.centroid.is_some()
        && match query.verify_speaker {
            Some(false) => false,
            Some(true) => !is_ptt || profile.apply_to_ptt,
            None => profile.apply_to_ptt,
        };

    let pcm = Arc::new(pcm);
    let mut result = if should_verify {
        let started = std::time::Instant::now();
        let (emb_res, stt_res) = tokio::join!(
            state.speaker.embed_pcm16k(Arc::clone(&pcm)),
            state
                .stt
                .transcribe_pcm16k(Arc::clone(&pcm), duration_ms, stt_prompt.as_deref()),
        );
        let emb_result = emb_res.map_err(map_speaker_error)?;
        let speech_ms = emb_result.speech_ms;
        let centroid = profile
            .centroid
            .as_deref()
            .expect("speaker centroid checked is_some");
        let score = score_against_profile(&emb_result.embedding, centroid, &profile.samples);
        let effective_threshold = effective_speaker_threshold(profile.threshold, speech_ms);
        if score < effective_threshold {
            let allow_short_clip_grace = if duration_ms <= SHORT_CLIP_SPEAKER_GRACE_MAX_DURATION_MS
                && score
                    >= (effective_threshold - SHORT_CLIP_SPEAKER_GRACE_MARGIN)
                        .max(SHORT_CLIP_SPEAKER_GRACE_FLOOR)
            {
                if let Ok(ref stt_out) = stt_res {
                    let preview = preview_transcribe_text(
                        &stt_out.text,
                        stt_out.language.as_deref(),
                        query.strip_fillers,
                        &dict_config,
                    );
                    if preview.trim().is_empty() {
                        false
                    } else {
                        let sessions = load_merged_sessions(&state).await.unwrap_or_default();
                        should_allow_short_clip_chat_switch_grace(
                            duration_ms,
                            score,
                            effective_threshold,
                            &preview,
                            &sessions,
                            Utc::now(),
                        )
                    }
                } else {
                    false
                }
            } else {
                false
            };

            if allow_short_clip_grace {
                tracing::info!(
                    duration_ms,
                    speech_ms,
                    score,
                    effective_threshold,
                    base_threshold = profile.threshold,
                    "allowing short-clip chat-switch under speaker grace margin"
                );
            } else {
                tracing::info!(
                    duration_ms,
                    speech_ms,
                    rms,
                    score,
                    effective_threshold,
                    base_threshold = profile.threshold,
                    "transcribe rejected by speaker verification"
                );
                return Ok(Json(TranscribeResponse {
                    text: String::new(),
                    raw_text: None,
                    language: None,
                    duration_ms,
                    inference_ms: started.elapsed().as_millis() as u64,
                    speaker_verified: Some(false),
                    speaker_score: Some(score),
                    speaker_rejected: Some(true),
                }));
            }
        } else if score < profile.threshold {
            tracing::info!(
                duration_ms,
                speech_ms,
                score,
                effective_threshold,
                base_threshold = profile.threshold,
                "transcribe accepted under short-speech speaker threshold"
            );
        }
        let mut stt_out = stt_res.map_err(map_stt_error)?;
        stt_out.speaker_verified = Some(true);
        stt_out.speaker_score = Some(score);
        stt_out.speaker_rejected = Some(false);
        stt_out
    } else {
        state
            .stt
            .transcribe_pcm16k(Arc::clone(&pcm), duration_ms, stt_prompt.as_deref())
            .await
            .map_err(map_stt_error)?
    };

    result.raw_text = Some(result.text.clone());

    if query.strip_fillers {
        result.text = strip_filler_words(&result.text, result.language.as_deref());
    }

    result.text = apply_dictionary(&result.text, &dict_config);

    if result.text.trim().is_empty() {
        let raw_len = result.raw_text.as_deref().map_or(0, str::len);
        let peak_abs = pcm.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
        let clipped_samples = pcm.iter().filter(|s| s.abs() >= 0.995).count();
        tracing::info!(
            duration_ms,
            inference_ms = result.inference_ms,
            rms,
            peak_abs,
            clipped_samples,
            raw_len,
            strip_fillers = query.strip_fillers,
            bytes = bytes.len(),
            is_ptt,
            "transcribe returned empty transcript"
        );
    } else {
        tracing::info!(
            duration_ms,
            inference_ms = result.inference_ms,
            text_len = result.text.len(),
            is_ptt,
            "transcribe completed"
        );
    }

    Ok(Json(result))
}

async fn get_audio(
    State(state): State<AppState>,
    Path(raw_hash): Path<String>,
) -> Result<Response, ApiError> {
    let hash = raw_hash
        .strip_suffix(".opus")
        .or_else(|| raw_hash.strip_suffix(".ogg"))
        .or_else(|| raw_hash.strip_suffix(".mp3"))
        .or_else(|| raw_hash.strip_suffix(".wav"))
        .unwrap_or(&raw_hash);

    if hash.is_empty() || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(ApiError::bad_request("invalid audio hash"));
    }

    let cached = state
        .store
        .get_audio(hash)?
        .ok_or_else(|| ApiError::not_found(format!("audio clip {hash} not found")))?;

    let content_type = HeaderValue::from_str(&cached.content_type)
        .unwrap_or_else(|_| HeaderValue::from_static("audio/ogg;codecs=opus"));

    Ok((
        [
            (header::CONTENT_TYPE, content_type),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            ),
        ],
        cached.bytes,
    )
        .into_response())
}

fn is_valid_preview_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 128
        && !segment.starts_with('.')
        && !segment.ends_with('.')
        && !segment.contains("..")
        && segment
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn parse_ogg_opus_duration_ms(bytes: &[u8]) -> Option<u64> {
    let pre_skip = bytes
        .windows(8)
        .position(|w| w == b"OpusHead")
        .and_then(|pos| {
            let offset = pos + 10;
            let slice = bytes.get(offset..offset + 2)?;
            Some(u16::from_le_bytes([slice[0], slice[1]]) as u64)
        })
        .unwrap_or(0);

    // Scan backwards for the last OggS page with a valid non-negative granule position (48 kHz).
    let mut idx = bytes.len().checked_sub(14)?;
    loop {
        if &bytes[idx..idx + 4] == b"OggS" && bytes[idx + 4] == 0 {
            let granule = u64::from_le_bytes([
                bytes[idx + 6],
                bytes[idx + 7],
                bytes[idx + 8],
                bytes[idx + 9],
                bytes[idx + 10],
                bytes[idx + 11],
                bytes[idx + 12],
                bytes[idx + 13],
            ]);
            if granule != u64::MAX && granule > 0 {
                let samples = granule.saturating_sub(pre_skip);
                let ms = (samples.saturating_mul(1000)) / 48_000;
                if ms > 0 {
                    return Some(ms);
                }
            }
        }
        if idx == 0 {
            break;
        }
        idx -= 1;
    }
    None
}

async fn resolve_bundled_voice_preview(
    state: &AppState,
    voice_id: &str,
    effective_requested_model: Option<&str>,
    target_ns: &str,
    text: &str,
) -> Option<VoicePreviewResponse> {
    let previews_dir = state.config.voice_previews_dir.as_deref()?;
    let bucket = if is_google_chirp_voice(voice_id) {
        "chirp3-hd"
    } else if let Some(model_id) = effective_requested_model {
        model_id
    } else {
        target_ns.split_once(':')?.1
    };

    if !is_valid_preview_segment(bucket) || !is_valid_preview_segment(voice_id) {
        return None;
    }

    let path = previews_dir.join(bucket).join(format!("{voice_id}.opus"));
    let bytes = tokio::fs::read(&path).await.ok()?;
    if bytes.is_empty() {
        return None;
    }

    let duration_ms =
        parse_ogg_opus_duration_ms(&bytes).unwrap_or_else(|| estimate_duration_ms_from_text(text));

    Some(VoicePreviewResponse {
        voice_id: voice_id.to_string(),
        audio_url: format!("{API_PREFIX}/previews/{bucket}/{voice_id}.opus"),
        duration_ms,
        cached: true,
    })
}

async fn get_voice_preview(
    State(state): State<AppState>,
    Path((bucket, filename)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    if !is_valid_preview_segment(&bucket) {
        return Err(ApiError::bad_request("invalid preview bucket"));
    }
    let Some(stem) = filename.strip_suffix(".opus") else {
        return Err(ApiError::bad_request("invalid preview filename"));
    };
    if !is_valid_preview_segment(stem) {
        return Err(ApiError::bad_request("invalid preview filename"));
    }

    let Some(ref previews_dir) = state.config.voice_previews_dir else {
        return Err(ApiError::not_found("bundled voice preview not found"));
    };

    let path = previews_dir.join(&bucket).join(format!("{stem}.opus"));
    let bytes = match tokio::fs::read(&path).await {
        Ok(b) if !b.is_empty() => b,
        Ok(_) => return Err(ApiError::not_found("bundled voice preview not found")),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(ApiError::not_found("bundled voice preview not found"));
        }
        Err(err) => {
            return Err(ApiError::internal(format!(
                "failed reading bundled voice preview: {err}"
            )));
        }
    };

    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("audio/ogg; codecs=opus"),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            ),
        ],
        bytes,
    )
        .into_response())
}

struct ExtractedUpload {
    bytes: Vec<u8>,
    hint_mime: Option<String>,
    hint_filename: Option<String>,
}

async fn extract_attachment_multipart(
    multipart: &mut Multipart,
    max_mb: usize,
) -> Result<ExtractedUpload, ApiError> {
    let mut upload: Option<ExtractedUpload> = None;
    while let Some(field) = multipart.next_field().await.map_err(|e| {
        if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            ApiError::payload_too_large(format!("attachment exceeds {max_mb} MiB limit"))
        } else {
            ApiError::bad_request(format!("invalid multipart payload: {e}"))
        }
    })? {
        let name = field.name().unwrap_or_default().to_string();
        if name == "file" || name == "image" || upload.is_none() {
            let hint_filename = field.file_name().map(str::to_string);
            let hint_mime = field.content_type().map(str::to_string);
            let bytes = field.bytes().await.map_err(|e| {
                if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
                    ApiError::payload_too_large(format!("attachment exceeds {max_mb} MiB limit"))
                } else {
                    ApiError::bad_request(format!("failed reading attachment part: {e}"))
                }
            })?;
            if !bytes.is_empty() {
                upload = Some(ExtractedUpload {
                    bytes: bytes.to_vec(),
                    hint_mime,
                    hint_filename,
                });
                if name == "file" || name == "image" {
                    break;
                }
            }
        }
    }

    upload.ok_or_else(|| {
        ApiError::bad_request("multipart form must include a non-empty 'file' or 'image' field")
    })
}

async fn upload_attachment_route(
    State(state): State<AppState>,
    req: Request,
) -> Result<(StatusCode, Json<UploadAttachmentResponse>), ApiError> {
    let headers = req.headers().clone();
    check_sec_fetch_site(&headers)?;

    let max_bytes = max_attachment_upload_bytes();
    let max_mb = max_bytes / (1024 * 1024);

    let raw_content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let media_type = raw_content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    let upload = if media_type == "multipart/form-data" {
        let mut multipart = Multipart::from_request(req, &state)
            .await
            .map_err(|e| ApiError::bad_request(format!("invalid multipart request: {e}")))?;
        extract_attachment_multipart(&mut multipart, max_mb).await?
    } else {
        let hint_filename = headers
            .get("x-filename")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let hint_mime = (!raw_content_type.is_empty()).then(|| raw_content_type.to_string());
        let body = Bytes::from_request(req, &state).await.map_err(|e| {
            if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
                ApiError::payload_too_large(format!("attachment exceeds {max_mb} MiB limit"))
            } else {
                ApiError::bad_request(format!("failed reading attachment body: {e}"))
            }
        })?;
        ExtractedUpload {
            bytes: body.to_vec(),
            hint_mime,
            hint_filename,
        }
    };

    if upload.bytes.is_empty() {
        return Err(ApiError::bad_request("attachment payload must not be empty"));
    }
    if upload.bytes.len() > max_bytes {
        return Err(ApiError::payload_too_large(format!(
            "attachment exceeds {max_mb} MiB limit"
        )));
    }

    let detected = inspect_attachment(
        &upload.bytes,
        upload.hint_mime.as_deref(),
        upload.hint_filename.as_deref(),
    )
    .map_err(ApiError::bad_request)?;

    let id = new_attachment_id();
    let byte_len = upload.bytes.len() as u64;
    let now_ms = Utc::now().timestamp_millis();

    let attachments_dir = state.config.attachments_dir();
    let save_id = id.clone();
    let save_ext = detected.ext.clone();
    let save_bytes = upload.bytes;
    tokio::task::spawn_blocking(move || {
        save_attachment_file(&attachments_dir, &save_id, &save_ext, &save_bytes)
    })
    .await
    .map_err(|e| ApiError::internal(format!("attachment write task failed: {e}")))?
    .map_err(|e| ApiError::internal(format!("failed saving attachment: {e}")))?;

    state.store.insert_attachment(
        &id,
        &detected.ext,
        detected.mime,
        detected.width,
        detected.height,
        byte_len,
        detected.filename.as_deref(),
        now_ms,
    )?;

    // Lightweight opportunistic prune of expired attachments (> 7 days old).
    let cleanup_store = state.store.clone();
    let cleanup_dir = state.config.attachments_dir();
    tokio::spawn(async move {
        let cutoff_ms = Utc::now().timestamp_millis() - ATTACHMENT_RETENTION_MS;
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(pruned) = cleanup_store.prune_old_attachments(cutoff_ms) {
                for (old_id, old_ext) in pruned {
                    if let Ok(path) = attachment_file_path(&cleanup_dir, &old_id, &old_ext) {
                        let _ = std::fs::remove_file(path);
                    }
                }
            }
        })
        .await;
    });

    Ok((
        StatusCode::CREATED,
        Json(UploadAttachmentResponse {
            url: format!("{API_PREFIX}/attachments/{id}"),
            id,
            mime: detected.mime.to_string(),
            width: detected.width,
            height: detected.height,
            bytes: byte_len,
            filename: detected.filename,
        }),
    ))
}

fn is_inline_safe_attachment_mime(media: &str) -> bool {
    matches!(
        media,
        "image/png"
            | "image/jpeg"
            | "image/webp"
            | "image/gif"
            | "video/mp4"
            | "video/webm"
            | "application/pdf"
            | "text/plain"
            | "text/markdown"
            | "application/json"
            | "text/csv"
    ) || media.starts_with("audio/")
}

fn header_safe_attachment_filename(stored: &StoredAttachment) -> String {
    let fallback = format!("{}.{}", stored.id, stored.ext);
    let Some(raw) = stored.filename.as_deref() else {
        return fallback;
    };
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ' '))
        .collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() || trimmed.chars().all(|c| c == '.' || c == ' ') {
        fallback
    } else {
        trimmed.to_string()
    }
}

fn attachment_response_headers(stored: &StoredAttachment) -> (HeaderValue, HeaderValue) {
    let media = stored
        .mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    let is_inline = is_inline_safe_attachment_mime(&media);

    let content_type = if media == "text/html" || media == "image/svg+xml" {
        // Never serve HTML or SVG with an active MIME type that browsers could execute.
        HeaderValue::from_static("text/plain; charset=utf-8")
    } else if media.starts_with("text/") {
        let with_charset = format!("{media}; charset=utf-8");
        HeaderValue::from_str(&with_charset)
            .unwrap_or_else(|_| HeaderValue::from_static("text/plain; charset=utf-8"))
    } else {
        HeaderValue::from_str(&media)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"))
    };

    let disposition_name = header_safe_attachment_filename(stored);
    let content_disposition = if is_inline {
        if stored.filename.is_some() {
            HeaderValue::from_str(&format!("inline; filename=\"{disposition_name}\""))
                .unwrap_or_else(|_| HeaderValue::from_static("inline"))
        } else {
            HeaderValue::from_static("inline")
        }
    } else {
        HeaderValue::from_str(&format!("attachment; filename=\"{disposition_name}\""))
            .unwrap_or_else(|_| HeaderValue::from_static("attachment"))
    };

    (content_type, content_disposition)
}

async fn get_attachment_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    if !is_valid_attachment_id(&id) {
        return Err(ApiError::bad_request("invalid attachment id"));
    }

    let stored = state
        .store
        .get_attachment(&id)?
        .ok_or_else(|| ApiError::not_found(format!("attachment {id} not found")))?;

    let path = attachment_file_path(&state.config.attachments_dir(), &stored.id, &stored.ext)
        .map_err(ApiError::bad_request)?;

    let bytes = match tokio::fs::read(&path).await {
        Ok(b) => b,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(ApiError::not_found(format!("attachment {id} not found")));
        }
        Err(err) => {
            return Err(ApiError::internal(format!(
                "failed reading attachment {id}: {err}"
            )));
        }
    };

    let (content_type, content_disposition) = attachment_response_headers(&stored);

    Ok((
        [
            (header::CONTENT_TYPE, content_type),
            (header::CONTENT_DISPOSITION, content_disposition),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, max-age=604800"),
            ),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
            (
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static("default-src 'none'; sandbox"),
            ),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Debug, Default, Deserialize)]
struct StreamQuery {
    #[serde(default)]
    device_id: Option<String>,
}

fn format_sse_event(evt: &StreamEvent) -> Event {
    let mut builder = Event::default();
    match evt {
        StreamEvent::OpenUrl(_) => {
            builder = builder.event("open_url");
        }
        StreamEvent::BrowserAction(_) => {
            builder = builder.event("browser_action");
        }
        StreamEvent::WindowAction(_) => {
            builder = builder.event("window_action");
        }
        _ => {}
    }
    builder
        .json_data(evt)
        .unwrap_or_else(|_| Event::default().data("{}"))
}

async fn stream_events(
    State(state): State<AppState>,
    Query(query): Query<StreamQuery>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    // Subscribe BEFORE reading snapshot so no event between snapshot and live stream is missed
    let rx = state.events_tx.subscribe();
    let stream_guard = query
        .device_id
        .as_deref()
        .and_then(|id| state.acquire_device_stream(id));

    let snapshot = build_queue_snapshot(&state)?;
    let pending_open_urls = query
        .device_id
        .as_deref()
        .map(|id| state.drain_pending_open_urls(id))
        .unwrap_or_default();
    let replayed_open_ids: HashSet<String> =
        pending_open_urls.iter().map(|ev| ev.id.clone()).collect();

    let mut initial_events = Vec::with_capacity(1 + pending_open_urls.len());
    initial_events.push(Ok::<Event, Infallible>(format_sse_event(&snapshot)));
    for open_ev in pending_open_urls {
        initial_events.push(Ok::<Event, Infallible>(format_sse_event(
            &StreamEvent::OpenUrl(open_ev),
        )));
    }
    let initial = stream::iter(initial_events);

    let live = BroadcastStream::new(rx).filter_map(move |item| {
        let _keep_alive = &stream_guard;
        match item {
            Ok(evt) => {
                if let StreamEvent::OpenUrl(ref open_ev) = evt
                    && replayed_open_ids.contains(&open_ev.id)
                {
                    return None;
                }
                Some(Ok::<Event, Infallible>(format_sse_event(&evt)))
            }
            Err(_) => None,
        }
    });

    let mut ping_interval = tokio::time::interval_at(
        Instant::now() + Duration::from_secs(20),
        Duration::from_secs(20),
    );
    ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let heartbeat = stream::unfold(ping_interval, |mut interval| async move {
        interval.tick().await;
        Some((
            Ok::<Event, Infallible>(Event::default().event("ping").data("{}")),
            interval,
        ))
    });

    let combined = initial.chain(stream::select(live, heartbeat));
    Ok(Sse::new(combined).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("ping"),
    ))
}

async fn list_devices(State(state): State<AppState>) -> Result<Json<Vec<DeviceInfo>>, ApiError> {
    prune_stale_devices_best_effort(&state);
    let devices = state.hydrate_and_sort_devices(state.store.list_devices()?);
    Ok(Json(devices))
}

fn sanitize_short_label(raw: &str, max_chars: usize) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
}

async fn register_device(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RegisterDeviceRequest>,
) -> Result<Json<DeviceInfo>, ApiError> {
    check_sec_fetch_site(&headers)?;

    if req.device_id.trim().is_empty() {
        return Err(ApiError::bad_request("device_id must not be empty"));
    }
    let label = if req.label.trim().is_empty() {
        req.device_id.trim()
    } else {
        req.label.trim()
    };
    let platform = if req.platform.trim().is_empty() {
        "unknown".to_string()
    } else {
        req.platform.trim().to_ascii_lowercase()
    };
    let app_version = req
        .app_version
        .as_deref()
        .map(|v| sanitize_short_label(v, MAX_APP_VERSION_CHARS))
        .filter(|v| !v.is_empty());

    let mut device = state.store.register_device(
        req.device_id.trim(),
        label,
        &platform,
        app_version.as_deref(),
        req.version_code,
    )?;
    tracing::info!(
        device_id = %device.device_id,
        platform = %device.platform,
        label = %device.label,
        app_version = ?device.app_version,
        version_code = ?device.version_code,
        "device registered"
    );
    state.record_device_seen(&device.device_id);
    prune_stale_devices_best_effort(&state);
    device.online = state.is_device_connected(&device.device_id);
    if device.platform == "tv"
        && let Ok(all_devices) = state.store.list_devices()
    {
        let active_speaker = state.store.active_speaker_device_id().ok().flatten();
        let hydrated = state.hydrate_and_sort_devices(all_devices);
        state.broadcast(StreamEvent::SpeakerChanged {
            active_speaker_device_id: active_speaker,
            devices: hydrated,
        });
    }
    Ok(Json(device))
}

async fn post_device_diagnostics(
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<ClientDiagnosticRequest>,
) -> Result<StatusCode, ApiError> {
    check_sec_fetch_site(&headers)?;

    let device_id = sanitize_short_label(&id, 128);
    if device_id.is_empty() {
        return Err(ApiError::bad_request("device_id must not be empty"));
    }
    let event = sanitize_short_label(&req.event, MAX_DIAGNOSTIC_EVENT_CHARS);
    if event.is_empty() {
        return Err(ApiError::bad_request("event must not be empty"));
    }
    let app_version = req
        .app_version
        .as_deref()
        .map(|v| sanitize_short_label(v, MAX_APP_VERSION_CHARS))
        .filter(|v| !v.is_empty());

    let fields_json =
        serde_json::to_string(&req.fields).unwrap_or_else(|_| "{}".to_string());
    if fields_json.len() > MAX_DIAGNOSTIC_FIELDS_BYTES {
        return Err(ApiError::payload_too_large(format!(
            "diagnostic fields exceed {MAX_DIAGNOSTIC_FIELDS_BYTES} byte limit"
        )));
    }

    tracing::info!(
        device_id = %device_id,
        event = %event,
        app_version = ?app_version,
        version_code = ?req.version_code,
        fields = %fields_json,
        "client diagnostics"
    );
    Ok(StatusCode::NO_CONTENT)
}

async fn claim_active_speaker(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ActiveSpeakerRequest>,
) -> Result<Json<Vec<DeviceInfo>>, ApiError> {
    check_sec_fetch_site(&headers)?;

    if req.device_id.trim().is_empty() {
        return Err(ApiError::bad_request("device_id must not be empty"));
    }

    let devices = state.store.claim_active_speaker(
        req.device_id.trim(),
        req.label.as_deref(),
        req.platform.as_deref(),
    )?;
    state.record_device_activity(req.device_id.trim());
    let devices = state.hydrate_and_sort_devices(devices);

    state.broadcast(StreamEvent::SpeakerChanged {
        active_speaker_device_id: Some(req.device_id.trim().to_string()),
        devices: devices.clone(),
    });

    Ok(Json(devices))
}

async fn set_dnd(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<DndRequest>,
) -> Result<Json<DeviceInfo>, ApiError> {
    check_sec_fetch_site(&headers)?;

    if req.device_id.trim().is_empty() {
        return Err(ApiError::bad_request("device_id must not be empty"));
    }

    let mut device = state
        .store
        .set_device_dnd(req.device_id.trim(), req.enabled)?;
    device.online = state.is_device_connected(&device.device_id);

    state.broadcast(StreamEvent::DndChanged {
        device_id: device.device_id.clone(),
        enabled: device.dnd_enabled,
    });

    Ok(Json(device))
}

async fn subscribe_push(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<PushSubscriptionRequest>,
) -> Result<Json<OkResponse>, ApiError> {
    check_sec_fetch_site(&headers)?;

    if req.endpoint.trim().is_empty()
        || req.p256dh.trim().is_empty()
        || req.auth_secret.trim().is_empty()
    {
        return Err(ApiError::bad_request(
            "endpoint, p256dh, and auth_secret are required",
        ));
    }

    state.store.upsert_push_subscription(&StoredPushSubscription {
        device_id: req.device_id.trim().to_string(),
        endpoint: req.endpoint.trim().to_string(),
        p256dh: req.p256dh.trim().to_string(),
        auth_secret: req.auth_secret.trim().to_string(),
    })?;

    Ok(Json(OkResponse { ok: true }))
}

fn find_agent_bus_peer<'a>(
    peer: &str,
    bus_sessions: &'a [RoutableSession],
) -> Option<&'a RoutableSession> {
    let peer = peer.trim();
    bus_sessions
        .iter()
        .filter(|s| s.peer == peer)
        .max_by_key(|s| s.listening)
}

#[derive(Debug, Default, Deserialize)]
struct ListSessionsQuery {
    #[serde(default)]
    refresh: Option<String>,
}

fn explicit_nickname_override(
    peer: &str,
    nickname_overrides: &BTreeMap<String, String>,
) -> Option<String> {
    nickname_overrides
        .get(peer.trim())
        .and_then(|v| sanitize_nickname(Some(v)))
}

fn has_explicit_voice_override(peer: &str, voice_overrides: &BTreeMap<String, String>) -> bool {
    voice_overrides
        .get(peer.trim())
        .is_some_and(|v| !v.trim().is_empty())
}

fn effective_peer_nickname_lower(
    session: &RoutableSession,
    nickname_overrides: &BTreeMap<String, String>,
) -> Option<String> {
    explicit_nickname_override(&session.peer, nickname_overrides)
        .or_else(|| sanitize_nickname(session.nickname.as_deref()))
        .map(|n| n.to_ascii_lowercase())
}

fn rank_agent_bus_candidate<'a>(
    session: &'a RoutableSession,
    nickname_overrides: &BTreeMap<String, String>,
    voice_overrides: &BTreeMap<String, String>,
) -> (
    bool,
    bool,
    bool,
    DateTime<Utc>,
    bool,
    DateTime<Utc>,
    std::cmp::Reverse<usize>,
    std::cmp::Reverse<&'a str>,
) {
    agent_bus_candidate_rank(
        session,
        explicit_nickname_override(&session.peer, nickname_overrides).is_some(),
        has_explicit_voice_override(&session.peer, voice_overrides),
    )
}

/// Filter shadow `agent-bus`-only duplicate peers out of a merged session list while
/// keeping every canonical native VoxLoop session, every `agent-bus` peer with a
/// distinct explicit user nickname override, every distinct `agent-bus` peer, and
/// the single best candidate when multiple `agent-bus`-only peers share a
/// `(harness, host, suffix)` or `(harness, host, non-generic title)`.
pub fn dedupe_shadow_agent_bus_peers(
    sessions: Vec<RoutableSession>,
    nickname_overrides: &BTreeMap<String, String>,
    voice_overrides: &BTreeMap<String, String>,
) -> Vec<RoutableSession> {
    type DedupeKey = (&'static str, String, String);

    let mut canonical_peers: HashSet<String> = HashSet::new();
    let mut canonical_suffix_nicknames: HashMap<DedupeKey, HashSet<String>> = HashMap::new();
    let mut canonical_title_nicknames: HashMap<DedupeKey, HashSet<String>> = HashMap::new();

    for session in &sessions {
        if session.source != SessionSource::Voxloop {
            continue;
        }
        canonical_peers.insert(session.peer.trim().to_string());
        let canonical_nick = effective_peer_nickname_lower(session, nickname_overrides);
        if let Some(host) = normalized_host(&session.host) {
            if let Some(suffix) = extract_session_hex_suffix(&session.peer) {
                let entry = canonical_suffix_nicknames
                    .entry((session.harness.as_str(), host.clone(), suffix))
                    .or_default();
                if let Some(ref nick) = canonical_nick {
                    entry.insert(nick.clone());
                }
            }
            if let Some(title) = normalized_dedupe_title(session.title.as_deref()) {
                let entry = canonical_title_nicknames
                    .entry((session.harness.as_str(), host, title))
                    .or_default();
                if let Some(nick) = canonical_nick {
                    entry.insert(nick);
                }
            }
        }
    }

    let mut kept: Vec<RoutableSession> = Vec::with_capacity(sessions.len());
    let mut bus_candidates: Vec<RoutableSession> = Vec::new();

    for session in sessions {
        if session.source == SessionSource::Voxloop {
            kept.push(session);
            continue;
        }

        let peer = session.peer.trim();
        if canonical_peers.contains(peer) {
            continue;
        }

        if let Some(host) = normalized_host(&session.host) {
            let suffix_match = extract_session_hex_suffix(&session.peer).and_then(|suffix| {
                canonical_suffix_nicknames.get(&(session.harness.as_str(), host.clone(), suffix))
            });
            let title_match = normalized_dedupe_title(session.title.as_deref()).and_then(|title| {
                canonical_title_nicknames.get(&(session.harness.as_str(), host, title))
            });

            if suffix_match.is_some() || title_match.is_some() {
                let is_distinct_override = explicit_nickname_override(peer, nickname_overrides)
                    .map(|n| n.to_ascii_lowercase())
                    .is_some_and(|override_lower| {
                        let matches_suffix_nick =
                            suffix_match.is_some_and(|nicks| nicks.contains(&override_lower));
                        let matches_title_nick =
                            title_match.is_some_and(|nicks| nicks.contains(&override_lower));
                        !matches_suffix_nick && !matches_title_nick
                    });

                if !is_distinct_override {
                    continue;
                }
            }
        }

        bus_candidates.push(session);
    }

    let n = bus_candidates.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn uf_find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    fn uf_union(parent: &mut [usize], a: usize, b: usize) {
        let ra = uf_find(parent, a);
        let rb = uf_find(parent, b);
        if ra != rb {
            parent[rb] = ra;
        }
    }

    let mut seen_by_peer: HashMap<String, usize> = HashMap::with_capacity(n);
    let mut seen_by_suffix: HashMap<DedupeKey, usize> = HashMap::new();
    let mut seen_by_title: HashMap<DedupeKey, usize> = HashMap::new();

    for (idx, session) in bus_candidates.iter().enumerate() {
        let peer_key = session.peer.trim().to_string();
        if let Some(&prev) = seen_by_peer.get(&peer_key) {
            uf_union(&mut parent, prev, idx);
        } else {
            seen_by_peer.insert(peer_key, idx);
        }

        if let Some(host) = normalized_host(&session.host) {
            if let Some(suffix) = extract_session_hex_suffix(&session.peer) {
                let key = (session.harness.as_str(), host.clone(), suffix);
                if let Some(&prev) = seen_by_suffix.get(&key) {
                    uf_union(&mut parent, prev, idx);
                } else {
                    seen_by_suffix.insert(key, idx);
                }
            }
            if let Some(title) = normalized_dedupe_title(session.title.as_deref()) {
                let key = (session.harness.as_str(), host, title);
                if let Some(&prev) = seen_by_title.get(&key) {
                    uf_union(&mut parent, prev, idx);
                } else {
                    seen_by_title.insert(key, idx);
                }
            }
        }
    }

    let mut groups: HashMap<usize, Vec<RoutableSession>> = HashMap::new();
    for (idx, session) in bus_candidates.into_iter().enumerate() {
        let root = uf_find(&mut parent, idx);
        groups.entry(root).or_default().push(session);
    }

    for group in groups.into_values() {
        if group.len() == 1 {
            kept.extend(group);
            continue;
        }

        let any_explicit_override = group
            .iter()
            .any(|s| explicit_nickname_override(&s.peer, nickname_overrides).is_some());

        if any_explicit_override {
            let distinct_nicks: HashSet<String> = group
                .iter()
                .filter_map(|s| effective_peer_nickname_lower(s, nickname_overrides))
                .collect();
            if distinct_nicks.len() >= 2 {
                let mut best_by_nick: HashMap<String, RoutableSession> = HashMap::new();
                for session in group {
                    if let Some(nick) = effective_peer_nickname_lower(&session, nickname_overrides)
                    {
                        match best_by_nick.entry(nick) {
                            std::collections::hash_map::Entry::Vacant(slot) => {
                                slot.insert(session);
                            }
                            std::collections::hash_map::Entry::Occupied(mut slot) => {
                                if rank_agent_bus_candidate(
                                    &session,
                                    nickname_overrides,
                                    voice_overrides,
                                ) > rank_agent_bus_candidate(
                                    slot.get(),
                                    nickname_overrides,
                                    voice_overrides,
                                ) {
                                    slot.insert(session);
                                }
                            }
                        }
                    }
                }
                kept.extend(best_by_nick.into_values());
                continue;
            }
        }

        if let Some(best) = group.into_iter().max_by(|a, b| {
            rank_agent_bus_candidate(a, nickname_overrides, voice_overrides).cmp(
                &rank_agent_bus_candidate(b, nickname_overrides, voice_overrides),
            )
        }) {
            kept.push(best);
        }
    }

    sort_merged_sessions(&mut kept);
    kept
}

async fn load_merged_sessions_with_bus(
    state: &AppState,
    force_refresh: bool,
) -> Result<(Vec<RoutableSession>, Vec<RoutableSession>), ApiError> {
    let mut standalone = state.store.list_recent_sessions(SESSION_MAX_AGE_SECS)?;
    for session in &mut standalone {
        session.listening = state.is_session_listening(&session.peer);
    }
    let mut bus_sessions = state.cached_agent_bus_sessions(force_refresh).await;
    if let Ok(latest_voices) = state.store.latest_voices_by_peer()
        && !latest_voices.is_empty()
    {
        for session in standalone.iter_mut().chain(bus_sessions.iter_mut()) {
            if let Some(voice) = latest_voices.get(session.peer.trim()) {
                session.last_voice_id = Some(voice.clone());
            }
        }
    }
    if let Ok(latest_interactions) = state.store.latest_interactions_by_peer()
        && !latest_interactions.is_empty()
    {
        for session in standalone.iter_mut().chain(bus_sessions.iter_mut()) {
            if let Some(&ts) = latest_interactions.get(session.peer.trim()) {
                session.last_interaction_at = Some(ts);
            }
        }
    }
    let bus_snapshot = bus_sessions.clone();
    let overrides = effective_session_nicknames(state);
    let voice_overrides = effective_session_voices(state);
    let standalone_peers: HashSet<String> = standalone
        .iter()
        .map(|s| s.peer.trim().to_string())
        .collect();
    let (merge_bus, deferred_bus): (Vec<_>, Vec<_>) = bus_sessions.into_iter().partition(|s| {
        let peer = s.peer.trim();
        standalone_peers.contains(peer)
            || (explicit_nickname_override(peer, &overrides).is_none()
                && !has_explicit_voice_override(peer, &voice_overrides))
    });
    let mut merged = merge_sessions(standalone, merge_bus);
    merged.extend(deferred_bus);
    merged = dedupe_shadow_agent_bus_peers(merged, &overrides, &voice_overrides);
    let friendly_names_enabled = effective_friendly_names_enabled(state);
    resolve_session_nicknames(&mut merged, &overrides, friendly_names_enabled);
    Ok((merged, bus_snapshot))
}

async fn load_merged_sessions(state: &AppState) -> Result<Vec<RoutableSession>, ApiError> {
    Ok(load_merged_sessions_with_bus(state, false).await?.0)
}

async fn list_sessions(
    State(state): State<AppState>,
    Query(query): Query<ListSessionsQuery>,
) -> Result<Json<Vec<RoutableSession>>, ApiError> {
    let force_refresh = parse_query_bool(query.refresh.as_deref());
    let sessions = load_merged_sessions_with_bus(&state, force_refresh).await?.0;
    Ok(Json(sessions))
}

async fn register_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RegisterSessionRequest>,
) -> Result<Json<RoutableSession>, ApiError> {
    check_bearer_auth(&headers, state.config.token.as_deref())?;

    if req.peer.trim().is_empty() {
        return Err(ApiError::bad_request("peer must not be empty"));
    }
    if req.host.trim().is_empty() {
        return Err(ApiError::bad_request("host must not be empty"));
    }
    if req.project.trim().is_empty() {
        return Err(ApiError::bad_request("project must not be empty"));
    }

    let explicit_nickname = sanitize_nickname(req.nickname.as_deref());
    let mut sanitized_req = req;
    sanitized_req.nickname = explicit_nickname.clone();

    let mut session = state.store.upsert_session(&sanitized_req)?;
    if let Some(ref new_name) = explicit_nickname {
        apply_agent_self_rename(&state, &session.peer, new_name, false)?;
    }

    let overrides = effective_session_nicknames(&state);
    let friendly_names_enabled = effective_friendly_names_enabled(&state);
    if let Some(override_name) = overrides.get(&session.peer) {
        session.nickname = Some(override_name.clone());
    } else if session.nickname.is_none() && friendly_names_enabled {
        let mut recent = state.store.list_recent_sessions(SESSION_MAX_AGE_SECS)?;
        resolve_session_nicknames(&mut recent, &overrides, true);
        session.nickname = recent
            .into_iter()
            .find(|s| s.peer == session.peer)
            .and_then(|s| s.nickname)
            .or_else(|| Some(deterministic_friendly_name_for_peer(&session.peer).to_string()));
    }

    let resolved_voice = resolve_peer_voice_metadata(&state, &session.peer, None).await;
    session.assigned_voice = Some(resolved_voice.voice_id);
    session.voice_label = resolved_voice.voice_label;
    session.voice_style_hint = resolved_voice.style_hint;

    Ok(Json(session))
}

#[derive(Debug, Deserialize)]
struct ListDispatchesQuery {
    limit: Option<usize>,
}

async fn list_dispatches_route(
    State(state): State<AppState>,
    Query(query): Query<ListDispatchesQuery>,
) -> Result<Json<Vec<SentDispatchItem>>, ApiError> {
    let limit = query.limit.unwrap_or(20);
    let dispatches = state.store.list_recent_dispatches(limit)?;
    Ok(Json(dispatches))
}

fn drain_and_broadcast_delivered(
    state: &AppState,
    peer: &str,
) -> Result<Vec<InboundDispatch>, ApiError> {
    let dispatches = state.store.drain_undelivered_dispatches(peer)?;
    if !dispatches.is_empty() {
        let ids = dispatches.iter().map(|d| d.id.clone()).collect();
        state.broadcast(StreamEvent::DispatchDelivered {
            ids,
            peer: peer.to_string(),
        });
    }
    Ok(dispatches)
}

async fn build_dispatch_wait_response(
    state: &AppState,
    peer: String,
    dispatches: Vec<InboundDispatch>,
    timed_out: bool,
) -> DispatchWaitResponse {
    let resolved_voice = resolve_peer_voice_metadata(state, &peer, None).await;
    DispatchWaitResponse {
        peer,
        dispatches,
        timed_out,
        assigned_voice: Some(resolved_voice.voice_id),
        voice_label: resolved_voice.voice_label,
        voice_style_hint: resolved_voice.style_hint,
    }
}

async fn wait_for_session_dispatch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(peer): Path<String>,
    Query(query): Query<WaitQuery>,
) -> Result<Json<DispatchWaitResponse>, ApiError> {
    check_bearer_auth(&headers, state.config.token.as_deref())?;

    let peer = peer.trim().to_string();
    if peer.is_empty() {
        return Err(ApiError::bad_request("peer must not be empty"));
    }

    let wait_dur = parse_wait_timeout(query.timeout.as_deref())?;

    // Mark session listening while this long-poll is active; guard clears listening on exit/drop.
    let _guard = state.acquire_session_waiter(&peer)?;

    // Subscribe BEFORE draining SQLite so no dispatch can race between check and wait.
    let mut rx = state.dispatch_tx.subscribe();

    let pending = drain_and_broadcast_delivered(&state, &peer)?;
    if !pending.is_empty() {
        return Ok(Json(
            build_dispatch_wait_response(&state, peer, pending, false).await,
        ));
    }

    if wait_dur.is_zero() {
        return Ok(Json(
            build_dispatch_wait_response(&state, peer, Vec::new(), true).await,
        ));
    }

    let deadline = Instant::now() + wait_dur;
    loop {
        match timeout_at(deadline, rx.recv()).await {
            Ok(Ok(notified_peer)) if notified_peer == peer => {
                let dispatches = drain_and_broadcast_delivered(&state, &peer)?;
                if !dispatches.is_empty() {
                    return Ok(Json(
                        build_dispatch_wait_response(&state, peer, dispatches, false).await,
                    ));
                }
            }
            Ok(Ok(_)) => continue,
            Ok(Err(RecvError::Lagged(_))) => {
                let dispatches = drain_and_broadcast_delivered(&state, &peer)?;
                if !dispatches.is_empty() {
                    return Ok(Json(
                        build_dispatch_wait_response(&state, peer, dispatches, false).await,
                    ));
                }
            }
            Ok(Err(RecvError::Closed)) => {
                let dispatches = drain_and_broadcast_delivered(&state, &peer)?;
                let timed_out = dispatches.is_empty();
                return Ok(Json(
                    build_dispatch_wait_response(&state, peer, dispatches, timed_out).await,
                ));
            }
            Err(_) => {
                let dispatches = drain_and_broadcast_delivered(&state, &peer)?;
                let timed_out = dispatches.is_empty();
                return Ok(Json(
                    build_dispatch_wait_response(&state, peer, dispatches, timed_out).await,
                ));
            }
        }
    }
}

fn format_dispatch_sse_event(payload: &DispatchWaitResponse) -> Event {
    Event::default()
        .event("dispatch")
        .json_data(payload)
        .unwrap_or_else(|_| Event::default().event("dispatch").data("{}"))
}

async fn stream_session_dispatch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(peer): Path<String>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    check_bearer_auth(&headers, state.config.token.as_deref())?;

    let peer = peer.trim().to_string();
    if peer.is_empty() {
        return Err(ApiError::bad_request("peer must not be empty"));
    }

    // Hold ONE waiter guard for the entire SSE connection lifetime so `listening` stays stably true.
    let guard = state.acquire_session_waiter(&peer)?;

    // Subscribe BEFORE draining SQLite so no dispatch can race between initial drain and live stream.
    let rx = state.dispatch_tx.subscribe();

    let pending = drain_and_broadcast_delivered(&state, &peer)?;
    let initial_event = if !pending.is_empty() {
        let payload = build_dispatch_wait_response(&state, peer.clone(), pending, false).await;
        format_dispatch_sse_event(&payload)
    } else {
        // Flush response stream immediately without emitting a spurious dispatch frame.
        Event::default().comment("connected")
    };
    let initial = stream::once(async move { Ok::<Event, Infallible>(initial_event) });

    let live = stream::unfold(
        (state, peer, rx, guard),
        |(state, peer, mut rx, guard)| async move {
            loop {
                match rx.recv().await {
                    Ok(notified_peer) if notified_peer == peer => {
                        match drain_and_broadcast_delivered(&state, &peer) {
                            Ok(dispatches) if !dispatches.is_empty() => {
                                let payload = build_dispatch_wait_response(
                                    &state,
                                    peer.clone(),
                                    dispatches,
                                    false,
                                )
                                .await;
                                return Some((
                                    Ok::<Event, Infallible>(format_dispatch_sse_event(&payload)),
                                    (state, peer, rx, guard),
                                ));
                            }
                            Ok(_) => continue,
                            Err(err) => {
                                warn!(
                                    peer = %peer,
                                    error = %err.message,
                                    "failed draining dispatches on session stream"
                                );
                                continue;
                            }
                        }
                    }
                    Ok(_) => continue,
                    Err(RecvError::Lagged(_)) => {
                        match drain_and_broadcast_delivered(&state, &peer) {
                            Ok(dispatches) if !dispatches.is_empty() => {
                                let payload = build_dispatch_wait_response(
                                    &state,
                                    peer.clone(),
                                    dispatches,
                                    false,
                                )
                                .await;
                                return Some((
                                    Ok::<Event, Infallible>(format_dispatch_sse_event(&payload)),
                                    (state, peer, rx, guard),
                                ));
                            }
                            Ok(_) => continue,
                            Err(err) => {
                                warn!(
                                    peer = %peer,
                                    error = %err.message,
                                    "failed draining dispatches after broadcast lag"
                                );
                                continue;
                            }
                        }
                    }
                    Err(RecvError::Closed) => {
                        if let Ok(dispatches) = drain_and_broadcast_delivered(&state, &peer)
                            && !dispatches.is_empty()
                        {
                            let payload = build_dispatch_wait_response(
                                &state,
                                peer.clone(),
                                dispatches,
                                false,
                            )
                            .await;
                            return Some((
                                Ok::<Event, Infallible>(format_dispatch_sse_event(&payload)),
                                (state, peer, rx, guard),
                            ));
                        }
                        drop(guard);
                        return None;
                    }
                }
            }
        },
    );

    let combined = initial.chain(live);
    Ok(Sse::new(combined).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(20))
            .text("keepalive"),
    ))
}

async fn get_dispatch_config_route(
    State(state): State<AppState>,
) -> Json<DispatchConfigResponse> {
    Json(build_dispatch_config(&state))
}

async fn update_dispatch_config_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpdateDispatchConfigRequest>,
) -> Result<Json<DispatchConfigResponse>, ApiError> {
    check_sec_fetch_site(&headers)?;

    if let Some(raw) = req.default_target {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            state.store.delete_setting("dispatch_default_target")?;
        } else {
            state.store.set_setting("dispatch_default_target", trimmed)?;
        }
    } else if req.friendly_names_enabled.is_none()
        && req.session_nickname.is_none()
        && req.session_order.is_none()
    {
        state.store.delete_setting("dispatch_default_target")?;
    }

    if let Some(enabled) = req.friendly_names_enabled {
        state.store.set_setting(
            SETTING_FRIENDLY_NAMES,
            if enabled { "true" } else { "false" },
        )?;
    }

    if let Some(upd) = req.session_nickname {
        let peer = upd.peer.trim();
        if peer.is_empty() {
            return Err(ApiError::bad_request(
                "session_nickname.peer must not be empty",
            ));
        }
        let mut nicknames = effective_session_nicknames(&state);
        let cleaned = sanitize_nickname(upd.nickname.as_deref())
            .filter(|s| !s.eq_ignore_ascii_case("auto"));
        match cleaned {
            Some(name) => {
                nicknames.insert(peer.to_string(), name);
            }
            None => {
                nicknames.remove(peer);
                let _ = state.store.update_session_nickname(peer, None);
            }
        }
        save_session_nicknames(&state, &nicknames)?;
    }

    if let Some(order) = req.session_order {
        let saved = save_session_order(&state, &order)?;
        state.broadcast(StreamEvent::SessionOrderUpdated {
            session_order: saved,
        });
    }

    Ok(Json(build_dispatch_config(&state)))
}

async fn match_dispatch_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<DispatchMatchRequest>,
) -> Result<Json<DispatchMatchResponse>, ApiError> {
    check_sec_fetch_site(&headers)?;

    if req.transcript.trim().is_empty() {
        return Err(ApiError::bad_request("transcript must not be empty"));
    }

    let sessions = load_merged_sessions(&state).await?;
    let default_target = effective_default_dispatch_target(&state);
    let now = Utc::now();

    // Stage 1: fast deterministic phonetic/fuzzy rules (<1 ms).
    let stage1 = match_dispatch_at(&req.transcript, &sessions, now);
    if stage1.matched.is_some() {
        return Ok(Json(stage1));
    }

    // Stage 2: optional OpenAI-compatible LLM router when Stage 1 is ambiguous or unmatched.
    if !sessions.is_empty()
        && let (Some(url), Some(model)) = (
            state.config.dispatch_llm_url.as_deref(),
            state.config.dispatch_llm_model.as_deref(),
        )
    {
        let llm_cfg = DispatchLlmConfig {
            base_url: url,
            model,
            api_key: state.config.dispatch_llm_api_key.as_deref(),
            timeout_ms: state.config.dispatch_llm_timeout_ms,
        };
        if let Some(llm_resp) = match_dispatch_via_llm(
            &llm_cfg,
            &req.transcript,
            &sessions,
            req.active_notify_peer.as_deref(),
            req.active_notify_age_secs,
            &stage1,
        )
        .await
        {
            return Ok(Json(llm_resp));
        }
    }

    // Stage 3 server fallback for unaddressed speech (never marks explicit_address=true):
    // recent active_notify_peer (<=60s) -> configured default target -> sole listening session -> None.
    let response = apply_unaddressed_fallback(
        stage1,
        &req.transcript,
        &sessions,
        now,
        default_target.as_deref(),
        req.active_notify_peer.as_deref(),
        req.active_notify_age_secs,
    );
    Ok(Json(response))
}

async fn send_dispatch_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<DispatchSendRequest>,
) -> Result<Json<DispatchSendResponse>, ApiError> {
    check_sec_fetch_site(&headers)?;

    let peer = req.peer.trim();
    if peer.is_empty() {
        return Err(ApiError::bad_request("peer must not be empty"));
    }
    let attachments = state.store.resolve_attachments(&req.attachment_ids)?;
    let text = req.text.trim();
    if text.is_empty() && attachments.is_empty() {
        return Err(ApiError::bad_request("dispatch text must not be empty"));
    }

    if let Some(dev) = req.device_id.as_deref() {
        state.record_device_activity(dev);
    }

    let (sessions, bus_sessions) = load_merged_sessions_with_bus(&state, false)
        .await
        .unwrap_or_default();
    let matched_session = sessions
        .iter()
        .find(|s| s.peer == peer && s.source == req.source)
        .or_else(|| sessions.iter().find(|s| s.peer == peer));
    let project = matched_session
        .map(|s| s.project.as_str())
        .filter(|p| !p.trim().is_empty());
    let title = matched_session.and_then(|s| s.title.as_deref());

    match req.source {
        SessionSource::AgentBus => {
            if !state.enable_agent_bus {
                return Err(ApiError::service_unavailable(
                    "agent-bus bridge is disabled on this server",
                ));
            }
            let bus_body = format_dispatch_body_for_agent_bus(
                &state.config.attachments_dir(),
                text,
                &attachments,
            );
            let sent = send_via_agent_bus(peer, &bus_body).await.map_err(|err| match err {
                AgentBusError::NotInstalled => ApiError::service_unavailable(err.to_string()),
                AgentBusError::Timeout => ApiError::bad_gateway(err.to_string()),
                AgentBusError::Io(e) => ApiError::bad_gateway(format!("agent-bus io error: {e}")),
                AgentBusError::CommandFailed(msg) => {
                    ApiError::bad_gateway(format!("agent-bus delivery failed: {msg}"))
                }
            })?;
            let bus_listening = find_agent_bus_peer(peer, &bus_sessions).is_some_and(|s| s.listening);
            let dispatch = state.store.insert_dispatch(
                Some(&sent.id),
                peer,
                SessionSource::AgentBus,
                project,
                title,
                text,
                req.device_id.as_deref(),
                true,
                &attachments,
            )?;
            tracing::info!(
                dispatch_id = %dispatch.id,
                peer = %dispatch.peer,
                source = SessionSource::AgentBus.as_str(),
                text_len = text.len(),
                "dispatch sent"
            );
            state.broadcast(StreamEvent::DispatchSent {
                dispatch: dispatch.clone(),
            });
            Ok(Json(DispatchSendResponse {
                id: dispatch.id,
                peer: dispatch.peer,
                source: SessionSource::AgentBus,
                recipient_listening: sent.recipient_listening || bus_listening,
            }))
        }
        SessionSource::Voxloop => {
            let voxloop_listening = state.is_session_listening(peer);
            if !voxloop_listening
                && state.enable_agent_bus
                && let Some(bus_session) = find_agent_bus_peer(peer, &bus_sessions)
            {
                let bus_body = format_dispatch_body_for_agent_bus(
                    &state.config.attachments_dir(),
                    text,
                    &attachments,
                );
                match send_via_agent_bus(&bus_session.peer, &bus_body).await {
                    Ok(sent) => {
                        let recipient_listening = sent.recipient_listening || bus_session.listening;
                        let dispatch = state.store.insert_dispatch(
                            Some(&sent.id),
                            &bus_session.peer,
                            SessionSource::AgentBus,
                            project,
                            title,
                            text,
                            req.device_id.as_deref(),
                            true,
                            &attachments,
                        )?;
                        tracing::info!(
                            dispatch_id = %dispatch.id,
                            peer = %dispatch.peer,
                            source = SessionSource::AgentBus.as_str(),
                            text_len = text.len(),
                            "dispatch sent"
                        );
                        state.broadcast(StreamEvent::DispatchSent {
                            dispatch: dispatch.clone(),
                        });
                        return Ok(Json(DispatchSendResponse {
                            id: dispatch.id,
                            peer: dispatch.peer,
                            source: SessionSource::AgentBus,
                            recipient_listening,
                        }));
                    }
                    Err(err) => {
                        warn!(
                            peer = %peer,
                            error = %err,
                            "voxloop peer not listening and agent-bus fallback failed; queuing in voxloop store"
                        );
                    }
                }
            }

            let dispatch = state.store.insert_dispatch(
                None,
                peer,
                SessionSource::Voxloop,
                project,
                title,
                text,
                req.device_id.as_deref(),
                false,
                &attachments,
            )?;
            tracing::info!(
                dispatch_id = %dispatch.id,
                peer = %dispatch.peer,
                source = SessionSource::Voxloop.as_str(),
                text_len = text.len(),
                "dispatch sent"
            );
            state.broadcast(StreamEvent::DispatchSent {
                dispatch: dispatch.clone(),
            });
            state.notify_dispatch(peer);

            Ok(Json(DispatchSendResponse {
                id: dispatch.id,
                peer: dispatch.peer,
                source: SessionSource::Voxloop,
                recipient_listening: voxloop_listening,
            }))
        }
    }
}

fn is_mobile_or_pwa_device(device_id: &str) -> bool {
    let lower = device_id.trim().to_ascii_lowercase();
    lower.starts_with("android-") || lower.starts_with("pwa-")
}

struct DeviceTargetCandidate {
    device_id: String,
    connected: bool,
    is_last_active: bool,
    last_seen: DateTime<Utc>,
    stored_platform: Option<String>,
    stored_label: Option<String>,
}

fn collect_device_candidates(
    state: &AppState,
) -> Result<HashMap<String, DeviceTargetCandidate>, ApiError> {
    let last_active = state.last_active_device();
    let seen_map = state.device_last_seen_map();
    let connected_map: HashMap<String, DateTime<Utc>> =
        state.connected_devices_by_recency().into_iter().collect();

    let mut by_id: HashMap<String, DeviceTargetCandidate> = HashMap::new();

    for (id, seen) in &connected_map {
        by_id.insert(
            id.clone(),
            DeviceTargetCandidate {
                device_id: id.clone(),
                connected: true,
                is_last_active: last_active.as_deref() == Some(id.as_str()),
                last_seen: *seen,
                stored_platform: None,
                stored_label: None,
            },
        );
    }

    for (id, seen) in seen_map {
        by_id
            .entry(id.clone())
            .and_modify(|c| {
                if seen > c.last_seen {
                    c.last_seen = seen;
                }
            })
            .or_insert_with(|| DeviceTargetCandidate {
                is_last_active: last_active.as_deref() == Some(id.as_str()),
                connected: connected_map.contains_key(&id),
                device_id: id,
                last_seen: seen,
                stored_platform: None,
                stored_label: None,
            });
    }

    for dev in state.store.list_devices()? {
        let id = dev.device_id.trim().to_string();
        if id.is_empty() {
            continue;
        }
        let label = dev.label.trim().to_string();
        let stored_label = (!label.is_empty()).then_some(label);
        by_id
            .entry(id.clone())
            .and_modify(|c| {
                c.stored_platform = Some(dev.platform.clone());
                c.stored_label = stored_label.clone();
                if dev.last_seen_at > c.last_seen {
                    c.last_seen = dev.last_seen_at;
                }
            })
            .or_insert_with(|| DeviceTargetCandidate {
                is_last_active: last_active.as_deref() == Some(id.as_str()),
                connected: connected_map.contains_key(&id),
                device_id: id,
                last_seen: dev.last_seen_at,
                stored_platform: Some(dev.platform),
                stored_label,
            });
    }

    for sub in state.store.list_push_subscriptions()? {
        let id = sub.device_id.trim().to_string();
        if id.is_empty() {
            continue;
        }
        by_id.entry(id.clone()).or_insert_with(|| DeviceTargetCandidate {
            is_last_active: last_active.as_deref() == Some(id.as_str()),
            connected: connected_map.contains_key(&id),
            device_id: id,
            last_seen: DateTime::<Utc>::UNIX_EPOCH,
            stored_platform: None,
            stored_label: None,
        });
    }

    Ok(by_id)
}

fn pick_best_candidate<'a>(
    candidates: &'a HashMap<String, DeviceTargetCandidate>,
    predicate: impl Fn(&DeviceTargetCandidate) -> bool,
) -> Option<String> {
    let mut matched: Vec<&'a DeviceTargetCandidate> =
        candidates.values().filter(|c| predicate(c)).collect();
    matched.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| b.is_last_active.cmp(&a.is_last_active))
            .then_with(|| b.last_seen.cmp(&a.last_seen))
            .then_with(|| a.device_id.cmp(&b.device_id))
    });
    matched.first().map(|c| c.device_id.clone())
}

fn resolve_target_device(
    state: &AppState,
    requested: Option<&str>,
    allow_unregistered_exact_id: bool,
) -> Result<String, ApiError> {
    let selector = requested.map(str::trim).filter(|s| !s.is_empty());

    let Some(raw) = selector else {
        return resolve_active_device(state);
    };

    if raw.eq_ignore_ascii_case("active") {
        return resolve_active_device(state);
    }

    let candidates = collect_device_candidates(state)?;

    // 1. Exact device_id match against known devices takes priority over name matching.
    if let Some(exact) = candidates.get(raw) {
        return Ok(exact.device_id.clone());
    }

    // 2. Platform keywords: tv, android, windows, linux, macos.
    let lower = raw.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "tv" | "windows" | "linux" | "macos" | "android"
    ) {
        return resolve_platform_device(&candidates, &lower);
    }

    // 3. Registered device display name (label): case-insensitive exact match first,
    //    then case-insensitive substring match (live SSE-connected first, then last_seen).
    if let Some(found) = pick_best_candidate(&candidates, |c| {
        c.stored_label
            .as_deref()
            .is_some_and(|label| label.eq_ignore_ascii_case(raw))
    }) {
        return Ok(found);
    }

    if let Some(found) = pick_best_candidate(&candidates, |c| {
        c.stored_label
            .as_deref()
            .is_some_and(|label| label.to_ascii_lowercase().contains(&lower))
    }) {
        return Ok(found);
    }

    if allow_unregistered_exact_id {
        Ok(raw.to_string())
    } else {
        Err(ApiError::not_found(format!(
            "no matching VoxLoop device found for '{raw}'; pass --device <id|name|platform> or connect a client"
        )))
    }
}

fn resolve_active_device(state: &AppState) -> Result<String, ApiError> {
    if let Some(last_active) = state.last_active_device() {
        return Ok(last_active);
    }
    if let Some(active_speaker) = state.store.active_speaker_device_id()? {
        return Ok(active_speaker);
    }
    if let Some((connected_id, _)) = state.connected_devices_by_recency().into_iter().next() {
        return Ok(connected_id);
    }
    if let Some(sub) = state.store.list_push_subscriptions()?.into_iter().next()
        && !sub.device_id.trim().is_empty()
    {
        return Ok(sub.device_id.trim().to_string());
    }
    Err(ApiError::not_found(
        "no active VoxLoop device connected; pass --device <id> or connect a client",
    ))
}

fn resolve_platform_device(
    candidates: &HashMap<String, DeviceTargetCandidate>,
    platform: &str,
) -> Result<String, ApiError> {
    let prefix = format!("{platform}-");

    if let Some(found) = pick_best_candidate(candidates, |c| {
        c.device_id.to_ascii_lowercase().starts_with(&prefix)
            || c.stored_platform
                .as_deref()
                .is_some_and(|p| p.eq_ignore_ascii_case(platform))
    }) {
        return Ok(found);
    }

    if platform == "android"
        && let Some(found) =
            pick_best_candidate(candidates, |c| c.device_id.to_ascii_lowercase().starts_with("pwa-"))
    {
        return Ok(found);
    }

    Err(ApiError::not_found(format!(
        "no active VoxLoop {platform} device connected; pass --device <id> or connect a client"
    )))
}

async fn open_url_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<OpenUrlRequest>,
) -> Result<Json<OpenUrlResponse>, ApiError> {
    check_bearer_or_trusted_ui(&headers, state.config.token.as_deref())?;

    let clean_url =
        validate_http_url(&req.url).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let label = req
        .label
        .as_deref()
        .map(clamp_link_label)
        .filter(|s| !s.is_empty());
    let from_peer = req
        .from_peer
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let target_device = resolve_target_device(&state, req.device.as_deref(), true)?;

    let event = OpenUrlEvent {
        id: new_open_url_id(),
        url: clean_url.clone(),
        label,
        from_peer,
        target_device: target_device.clone(),
        created_at: Utc::now(),
    };

    let delivered_sse = state.is_device_connected(&target_device);
    if !delivered_sse {
        state.enqueue_pending_open_url(event.clone());
    }
    state.broadcast(StreamEvent::OpenUrl(event.clone()));

    let push_sent = if !delivered_sse || is_mobile_or_pwa_device(&target_device) {
        state.push.notify_open_url(&state.store, &event).await
    } else {
        0
    };

    Ok(Json(OpenUrlResponse {
        ok: true,
        id: event.id,
        url: clean_url,
        target_device,
        delivered_sse,
        push_sent,
    }))
}

async fn browser_action_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<BrowserActionRequest>,
) -> Result<Json<BrowserActionResponse>, ApiError> {
    check_bearer_or_trusted_ui(&headers, state.config.token.as_deref())?;

    let validated =
        validate_browser_action_request(&req).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let requested_device = req
        .device
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("tv");
    let target_device = resolve_target_device(&state, Some(requested_device), false)?;

    let event = BrowserActionEvent {
        id: new_browser_action_id(),
        action: validated.action.to_string(),
        target_device: target_device.clone(),
        amount: validated.amount,
        zoom_percent: validated.zoom_percent,
        selector: validated.selector,
        text: validated.text,
        dx: validated.dx,
        dy: validated.dy,
        submit: validated.submit,
        picture: validated.picture,
        from_peer: validated.from_peer,
        created_at: Utc::now(),
    };

    let delivered_sse = state.is_device_connected(&target_device);
    state.broadcast(StreamEvent::BrowserAction(event.clone()));

    if matches!(validated.action, "pointer_move" | "scroll_by") {
        tracing::debug!(
            action_id = %event.id,
            action = %event.action,
            target_device = %target_device,
            delivered_sse,
            dx = ?event.dx,
            dy = ?event.dy,
            from_peer = ?event.from_peer,
            "browser action dispatched"
        );
    } else {
        tracing::info!(
            action_id = %event.id,
            action = %event.action,
            target_device = %target_device,
            delivered_sse,
            amount = ?event.amount,
            zoom_percent = ?event.zoom_percent,
            picture = ?event.picture,
            from_peer = ?event.from_peer,
            "browser action dispatched"
        );
    }

    Ok(Json(BrowserActionResponse {
        ok: true,
        id: event.id,
        action: event.action,
        target_device,
        delivered_sse,
    }))
}

async fn window_action_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<WindowActionRequest>,
) -> Result<Json<WindowActionResponse>, ApiError> {
    check_bearer_or_trusted_ui(&headers, state.config.token.as_deref())?;

    let validated =
        validate_window_action_request(&req).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let requested_device = req
        .device
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("linux");
    let target_device = resolve_target_device(&state, Some(requested_device), false)?;

    let event = WindowActionEvent {
        id: new_window_action_id(),
        action: validated.action.to_string(),
        target_device: target_device.clone(),
        query: validated.query,
        from_peer: validated.from_peer,
        created_at: Utc::now(),
    };

    let delivered_sse = state.is_device_connected(&target_device);
    let pending = delivered_sse.then(|| state.register_pending_window_action(&event.id));

    state.broadcast(StreamEvent::WindowAction(event.clone()));

    tracing::info!(
        action_id = %event.id,
        action = %event.action,
        target_device = %target_device,
        delivered_sse,
        query = ?event.query,
        from_peer = ?event.from_peer,
        "desktop window action dispatched"
    );

    let Some((rx, _guard)) = pending else {
        let message = format!(
            "Target desktop device '{target_device}' is not connected to the live event stream"
        );
        return Ok(Json(WindowActionResponse {
            ok: false,
            id: event.id,
            action: event.action,
            target_device,
            delivered_sse: false,
            timed_out: false,
            message,
            windows: None,
            monitors: None,
            attachment_id: None,
        }));
    };

    let wait_duration = Duration::from_millis(validated.wait_ms);
    match tokio::time::timeout(wait_duration, rx).await {
        Ok(Ok(result)) => {
            let attachment_id = result
                .attachment_id
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());

            if event.action == "screenshot"
                && result.ok
                && let Some(att_id) = attachment_id.as_deref()
                && let Some(peer) = event
                    .from_peer
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                persist_screenshot_thread_message(&state, &event.id, peer, att_id, &result.message);
            }

            Ok(Json(WindowActionResponse {
                ok: result.ok,
                id: event.id,
                action: event.action,
                target_device,
                delivered_sse: true,
                timed_out: false,
                message: result.message,
                windows: result.windows,
                monitors: result.monitors,
                attachment_id,
            }))
        }
        Ok(Err(_)) | Err(_) => Ok(Json(WindowActionResponse {
            ok: false,
            id: event.id,
            action: event.action,
            target_device,
            delivered_sse: true,
            timed_out: true,
            message: "Desktop did not respond in time".to_string(),
            windows: None,
            monitors: None,
            attachment_id: None,
        })),
    }
}

fn persist_screenshot_thread_message(
    state: &AppState,
    action_id: &str,
    peer: &str,
    att_id: &str,
    raw_message: &str,
) {
    let attachment = match state.store.get_attachment(att_id) {
        Ok(Some(att)) => att.to_ref(),
        Ok(None) => {
            warn!(
                action_id = %action_id,
                attachment_id = %att_id,
                peer = %peer,
                "screenshot attachment not found in store; skipping thread message"
            );
            return;
        }
        Err(err) => {
            warn!(
                action_id = %action_id,
                attachment_id = %att_id,
                peer = %peer,
                error = %err,
                "failed looking up screenshot attachment; skipping thread message"
            );
            return;
        }
    };

    let session = match state.store.get_session(peer) {
        Ok(s) => s,
        Err(err) => {
            warn!(
                action_id = %action_id,
                peer = %peer,
                error = %err,
                "failed looking up session metadata for screenshot; continuing with defaults"
            );
            None
        }
    };

    let (harness, host, project, session_title, stored_session_nickname) = match session {
        Some(s) => (
            s.harness,
            s.host,
            s.project,
            s.title,
            sanitize_nickname(s.nickname.as_deref()),
        ),
        None => (HarnessKind::Other, String::new(), String::new(), None, None),
    };

    let friendly_names_enabled = effective_friendly_names_enabled(state);
    let sender_nickname = resolve_sender_nickname(
        state,
        peer,
        None,
        stored_session_nickname,
        friendly_names_enabled,
    );

    let trimmed_caption = raw_message.trim();
    let spoken_text = if trimmed_caption.is_empty() {
        "Captured screenshot".to_string()
    } else {
        trimmed_caption.to_string()
    };

    let now = Utc::now();
    let message = VoiceMessage {
        id: new_message_id(),
        mode: MessageMode::Notify,
        status: MessageStatus::Dismissed,
        agent_peer: peer.to_string(),
        harness,
        host,
        project,
        session_title,
        sender_nickname,
        spoken_text,
        lang: "en".to_string(),
        voice_id: String::new(),
        choices: Vec::new(),
        links: Vec::new(),
        attachments: vec![attachment],
        audio_hash: None,
        audio_url: None,
        duration_ms: None,
        intro_audio_url: None,
        intro_duration_ms: None,
        reply_text: None,
        reply_via: None,
        reply_attachments: Vec::new(),
        created_at: now,
        replied_at: Some(now),
    };

    if let Err(err) = state.store.insert_message(&message) {
        warn!(
            action_id = %action_id,
            attachment_id = %att_id,
            peer = %peer,
            error = %err,
            "failed inserting screenshot thread message"
        );
        return;
    }

    let unread_count = match state.store.count_waiting() {
        Ok(count) => count,
        Err(err) => {
            warn!(
                action_id = %action_id,
                peer = %peer,
                error = %err,
                "failed counting waiting messages after screenshot insert"
            );
            0
        }
    };

    state.broadcast(StreamEvent::MessageCreated {
        message,
        unread_count,
    });
}

async fn window_action_result_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<WindowActionResult>,
) -> Result<Json<OkResponse>, ApiError> {
    check_sec_fetch_site(&headers)?;

    if req.id.trim().is_empty() {
        return Err(ApiError::bad_request(
            "window action result id must not be empty",
        ));
    }

    let delivered = state.complete_pending_window_action(req);
    if !delivered {
        tracing::debug!("received desktop window action result with no active waiter");
    }

    Ok(Json(OkResponse { ok: true }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration as ChronoDuration;

    fn make_session(
        peer: &str,
        harness: HarnessKind,
        host: &str,
        title: Option<&str>,
        source: SessionSource,
        listening: bool,
        last_seen_at: DateTime<Utc>,
    ) -> RoutableSession {
        let id_prefix = match source {
            SessionSource::Voxloop => "voxloop",
            SessionSource::AgentBus => "agent-bus",
        };
        RoutableSession {
            id: format!("{id_prefix}:{peer}"),
            peer: peer.to_string(),
            harness,
            host: host.to_string(),
            project: peer.to_string(),
            title: title.map(str::to_string),
            nickname: None,
            source,
            listening,
            last_seen_at,
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        }
    }

    #[test]
    fn dedupe_native_voxloop_suppresses_agent_bus_shadows_by_hex_suffix() {
        let now = Utc::now();
        let sessions = vec![
            make_session(
                "claude-game-2a58",
                HarnessKind::Claude,
                "devbox",
                Some("Alpha Project"),
                SessionSource::Voxloop,
                true,
                now,
            ),
            make_session(
                "claude-world-2a58",
                HarnessKind::Claude,
                "devbox",
                Some("Worktree World"),
                SessionSource::AgentBus,
                true,
                now + ChronoDuration::seconds(5),
            ),
            make_session(
                "claude-films-2a58",
                HarnessKind::Claude,
                "DevBox ",
                Some("Worktree Films"),
                SessionSource::AgentBus,
                true,
                now + ChronoDuration::seconds(10),
            ),
            // 6-char hex suffix match is also supported.
            make_session(
                "claude-core-9f4e2a",
                HarnessKind::Claude,
                "devbox",
                Some("Core Engine"),
                SessionSource::Voxloop,
                false,
                now,
            ),
            make_session(
                "claude-helper-9f4e2a",
                HarnessKind::Claude,
                "devbox",
                Some("Helper Worktree"),
                SessionSource::AgentBus,
                true,
                now + ChronoDuration::seconds(2),
            ),
        ];

        let deduped =
            dedupe_shadow_agent_bus_peers(sessions, &BTreeMap::new(), &BTreeMap::new());
        let peers: Vec<&str> = deduped.iter().map(|s| s.peer.as_str()).collect();
        assert_eq!(peers, vec!["claude-game-2a58", "claude-core-9f4e2a"]);
    }

    #[test]
    fn dedupe_native_voxloop_suppresses_agent_bus_alias_with_same_title() {
        let now = Utc::now();
        let sessions = vec![
            make_session(
                "claude-main-ws",
                HarnessKind::Claude,
                "devbox",
                Some("Alpha Project"),
                SessionSource::Voxloop,
                true,
                now,
            ),
            make_session(
                "claude-alias-9419",
                HarnessKind::Claude,
                "devbox",
                Some("  alpha   project  "),
                SessionSource::AgentBus,
                false,
                now + ChronoDuration::seconds(5),
            ),
            // Generic titles ("workspace") must NOT trigger cross-peer title suppression.
            make_session(
                "claude-primary-a1b2",
                HarnessKind::Claude,
                "devbox",
                Some("workspace"),
                SessionSource::Voxloop,
                true,
                now,
            ),
            make_session(
                "claude-other-c3d4",
                HarnessKind::Claude,
                "devbox",
                Some("workspace"),
                SessionSource::AgentBus,
                true,
                now,
            ),
        ];

        let deduped =
            dedupe_shadow_agent_bus_peers(sessions, &BTreeMap::new(), &BTreeMap::new());
        let peers: Vec<&str> = deduped.iter().map(|s| s.peer.as_str()).collect();
        assert!(peers.contains(&"claude-main-ws"));
        assert!(!peers.contains(&"claude-alias-9419"));
        assert!(peers.contains(&"claude-primary-a1b2"));
        assert!(peers.contains(&"claude-other-c3d4"));
        assert_eq!(peers.len(), 3);
    }

    #[test]
    fn dedupe_preserves_distinct_agent_bus_peers_hosts_harnesses_and_non_session_suffixes() {
        let now = Utc::now();
        let sessions = vec![
            make_session(
                "claude-game-2a58",
                HarnessKind::Claude,
                "devbox",
                Some("Alpha Project"),
                SessionSource::Voxloop,
                true,
                now,
            ),
            // Distinct suffix and title on same host.
            make_session(
                "claude-docs-99ff",
                HarnessKind::Claude,
                "devbox",
                Some("Docs Review"),
                SessionSource::AgentBus,
                true,
                now,
            ),
            // Same suffix and title, but different host.
            make_session(
                "claude-films-2a58",
                HarnessKind::Claude,
                "other-box",
                Some("Alpha Project"),
                SessionSource::AgentBus,
                true,
                now,
            ),
            // Same suffix and title, but different harness.
            make_session(
                "agy-game-2a58",
                HarnessKind::Agy,
                "devbox",
                Some("Alpha Project"),
                SessionSource::AgentBus,
                true,
                now,
            ),
            // Generic year suffix (-2026) and English hex word (-cafe) must never false-match.
            make_session(
                "claude-plan-2026",
                HarnessKind::Claude,
                "devbox",
                Some("Roadmap"),
                SessionSource::Voxloop,
                true,
                now,
            ),
            make_session(
                "claude-budget-2026",
                HarnessKind::Claude,
                "devbox",
                Some("Budget"),
                SessionSource::AgentBus,
                true,
                now,
            ),
            make_session(
                "claude-menu-cafe",
                HarnessKind::Claude,
                "devbox",
                Some("Menu UI"),
                SessionSource::Voxloop,
                true,
                now,
            ),
            make_session(
                "claude-shop-cafe",
                HarnessKind::Claude,
                "devbox",
                Some("Shop API"),
                SessionSource::AgentBus,
                true,
                now,
            ),
        ];

        let expected_len = sessions.len();
        let deduped =
            dedupe_shadow_agent_bus_peers(sessions, &BTreeMap::new(), &BTreeMap::new());
        assert_eq!(deduped.len(), expected_len);
    }

    #[test]
    fn dedupe_collapses_multiple_agent_bus_only_peers_sharing_suffix_to_best() {
        let now = Utc::now();
        let mut sessions = vec![
            // Newer last_seen, but NOT listening -> must lose to listening peer.
            make_session(
                "claude-world-2a58",
                HarnessKind::Claude,
                "devbox",
                Some("Alpha Project"),
                SessionSource::AgentBus,
                false,
                now + ChronoDuration::seconds(30),
            ),
            // Listening, longer peer name, same timestamp.
            make_session(
                "claude-new-heroes-2a58",
                HarnessKind::Claude,
                "devbox",
                Some("Alpha Project"),
                SessionSource::AgentBus,
                true,
                now,
            ),
            // Listening, shortest peer name, same timestamp -> wins!
            make_session(
                "claude-game-2a58",
                HarnessKind::Claude,
                "devbox",
                Some("Alpha Project"),
                SessionSource::AgentBus,
                true,
                now,
            ),
        ];
        // Also verify highest last_interaction_at wins when listening ties.
        let mut interacted_group = vec![
            make_session(
                "claude-a-7b31",
                HarnessKind::Claude,
                "devbox",
                Some("Beta Project"),
                SessionSource::AgentBus,
                true,
                now,
            ),
            make_session(
                "claude-longer-7b31",
                HarnessKind::Claude,
                "devbox",
                Some("Beta Project"),
                SessionSource::AgentBus,
                true,
                now,
            ),
        ];
        interacted_group[1].last_interaction_at = Some(now + ChronoDuration::seconds(60));
        sessions.extend(interacted_group);

        let deduped =
            dedupe_shadow_agent_bus_peers(sessions, &BTreeMap::new(), &BTreeMap::new());
        let peers: Vec<&str> = deduped.iter().map(|s| s.peer.as_str()).collect();
        assert_eq!(peers.len(), 2);
        assert!(peers.contains(&"claude-game-2a58"));
        assert!(peers.contains(&"claude-longer-7b31"));
    }

    #[test]
    fn dedupe_preserves_agent_bus_peer_with_explicit_user_nickname() {
        let now = Utc::now();
        let sessions = vec![
            make_session(
                "claude-game-2a58",
                HarnessKind::Claude,
                "devbox",
                Some("Alpha Project"),
                SessionSource::Voxloop,
                true,
                now,
            ),
            make_session(
                "claude-films-2a58",
                HarnessKind::Claude,
                "devbox",
                Some("Alpha Project"),
                SessionSource::AgentBus,
                true,
                now,
            ),
            make_session(
                "claude-world-2a58",
                HarnessKind::Claude,
                "devbox",
                Some("Alpha Project"),
                SessionSource::AgentBus,
                true,
                now,
            ),
        ];
        let mut nickname_overrides = BTreeMap::new();
        nickname_overrides.insert("claude-films-2a58".to_string(), "Director".to_string());

        let deduped =
            dedupe_shadow_agent_bus_peers(sessions, &nickname_overrides, &BTreeMap::new());
        let peers: Vec<&str> = deduped.iter().map(|s| s.peer.as_str()).collect();
        assert_eq!(peers.len(), 2);
        assert!(peers.contains(&"claude-game-2a58"));
        assert!(peers.contains(&"claude-films-2a58"));
        assert!(!peers.contains(&"claude-world-2a58"));
    }

    #[test]
    fn dedupe_drops_agent_bus_shadow_despite_historical_voice_or_voice_override() {
        let now = Utc::now();
        let canonical = make_session(
            "claude-mobile-designer",
            HarnessKind::Claude,
            "devbox",
            Some("Mobile designer 3D"),
            SessionSource::Voxloop,
            true,
            now,
        );
        let mut shadow = make_session(
            "claude-mobile-designer-fcc3",
            HarnessKind::Claude,
            "devbox",
            Some("Mobile designer 3D"),
            SessionSource::AgentBus,
            false,
            now + ChronoDuration::seconds(10),
        );
        shadow.last_voice_id = Some("bm_george".to_string());

        let mut voice_overrides = BTreeMap::new();
        voice_overrides.insert(
            "claude-mobile-designer-fcc3".to_string(),
            "bm_george".to_string(),
        );

        let deduped = dedupe_shadow_agent_bus_peers(
            vec![canonical, shadow],
            &BTreeMap::new(),
            &voice_overrides,
        );
        let peers: Vec<&str> = deduped.iter().map(|s| s.peer.as_str()).collect();
        assert_eq!(peers, vec!["claude-mobile-designer"]);
    }

    #[test]
    fn dedupe_drops_agent_bus_shadow_with_identical_nickname_but_keeps_distinct_override() {
        let now = Utc::now();
        let mut canonical = make_session(
            "claude-game-2a58",
            HarnessKind::Claude,
            "devbox",
            Some("Game Project"),
            SessionSource::Voxloop,
            true,
            now,
        );
        canonical.nickname = Some("Game".to_string());

        let mut identical_nick_shadow = make_session(
            "claude-java-rpg-2a58",
            HarnessKind::Claude,
            "devbox",
            Some("Game Project"),
            SessionSource::AgentBus,
            true,
            now + ChronoDuration::seconds(5),
        );
        identical_nick_shadow.nickname = Some("Game".to_string());
        identical_nick_shadow.last_voice_id = Some("bm_george".to_string());

        let same_override_shadow = make_session(
            "claude-rpg-copy-2a58",
            HarnessKind::Claude,
            "devbox",
            Some("Game Project"),
            SessionSource::AgentBus,
            true,
            now + ChronoDuration::seconds(8),
        );

        let distinct_override_peer = make_session(
            "claude-custom-2a58",
            HarnessKind::Claude,
            "devbox",
            Some("Game Project"),
            SessionSource::AgentBus,
            true,
            now,
        );

        let mut nickname_overrides = BTreeMap::new();
        // Case-insensitive match with canonical nickname "Game" -> still a shadow, must drop.
        nickname_overrides.insert("claude-rpg-copy-2a58".to_string(), "game".to_string());
        // Distinct explicit user nickname override -> must be preserved.
        nickname_overrides.insert(
            "claude-custom-2a58".to_string(),
            "Custom Alias".to_string(),
        );

        let deduped = dedupe_shadow_agent_bus_peers(
            vec![
                canonical,
                identical_nick_shadow,
                same_override_shadow,
                distinct_override_peer,
            ],
            &nickname_overrides,
            &BTreeMap::new(),
        );
        let peers: Vec<&str> = deduped.iter().map(|s| s.peer.as_str()).collect();
        assert_eq!(peers.len(), 2);
        assert!(peers.contains(&"claude-game-2a58"));
        assert!(peers.contains(&"claude-custom-2a58"));
        assert!(!peers.contains(&"claude-java-rpg-2a58"));
        assert!(!peers.contains(&"claude-rpg-copy-2a58"));
    }

    #[test]
    fn dedupe_collapses_multiple_agent_bus_only_peers_sharing_title_to_best() {
        let now = Utc::now();
        let mut live_peer = make_session(
            "claude-commerce-sync",
            HarnessKind::Claude,
            "devbox",
            Some("Commerce integration"),
            SessionSource::AgentBus,
            true,
            now,
        );
        live_peer.last_voice_id = Some("bm_george".to_string());

        let idle_shadow = make_session(
            "claude-mobile-designer-8f36",
            HarnessKind::Claude,
            "devbox",
            Some("  commerce   integration  "),
            SessionSource::AgentBus,
            false,
            now + ChronoDuration::seconds(30),
        );

        // Two listening peers sharing a title where one has an explicit voice override -> override wins.
        let voice_pinned = make_session(
            "claude-billing-api",
            HarnessKind::Claude,
            "devbox",
            Some("Billing API"),
            SessionSource::AgentBus,
            true,
            now,
        );
        let newer_unpinned = make_session(
            "claude-billing-api-9c12",
            HarnessKind::Claude,
            "devbox",
            Some("Billing API"),
            SessionSource::AgentBus,
            true,
            now + ChronoDuration::seconds(20),
        );

        // Two AgentBus peers sharing a title with DISTINCT explicit user nickname overrides -> both kept.
        let custom_a = make_session(
            "claude-studio-a",
            HarnessKind::Claude,
            "devbox",
            Some("Design Studio"),
            SessionSource::AgentBus,
            true,
            now,
        );
        let custom_b = make_session(
            "claude-studio-b",
            HarnessKind::Claude,
            "devbox",
            Some("Design Studio"),
            SessionSource::AgentBus,
            true,
            now,
        );
        let studio_unconfigured_shadow = make_session(
            "claude-studio-4d1a",
            HarnessKind::Claude,
            "devbox",
            Some("Design Studio"),
            SessionSource::AgentBus,
            true,
            now + ChronoDuration::seconds(5),
        );

        // Generic titles ("workspace") must NOT collapse distinct AgentBus-only peers.
        let generic_a = make_session(
            "claude-alpha-1111",
            HarnessKind::Claude,
            "devbox",
            Some("workspace"),
            SessionSource::AgentBus,
            true,
            now,
        );
        let generic_b = make_session(
            "claude-beta-2222",
            HarnessKind::Claude,
            "devbox",
            Some("workspace"),
            SessionSource::AgentBus,
            false,
            now,
        );

        let mut nickname_overrides = BTreeMap::new();
        nickname_overrides.insert("claude-studio-a".to_string(), "Lead".to_string());
        nickname_overrides.insert("claude-studio-b".to_string(), "Reviewer".to_string());

        let mut voice_overrides = BTreeMap::new();
        voice_overrides.insert("claude-billing-api".to_string(), "af_heart".to_string());

        let deduped = dedupe_shadow_agent_bus_peers(
            vec![
                live_peer,
                idle_shadow,
                voice_pinned,
                newer_unpinned,
                custom_a,
                custom_b,
                studio_unconfigured_shadow,
                generic_a,
                generic_b,
            ],
            &nickname_overrides,
            &voice_overrides,
        );
        let peers: Vec<&str> = deduped.iter().map(|s| s.peer.as_str()).collect();
        assert_eq!(peers.len(), 6, "unexpected deduped peers: {peers:?}");
        assert!(peers.contains(&"claude-commerce-sync"));
        assert!(!peers.contains(&"claude-mobile-designer-8f36"));
        assert!(peers.contains(&"claude-billing-api"));
        assert!(!peers.contains(&"claude-billing-api-9c12"));
        assert!(peers.contains(&"claude-studio-a"));
        assert!(peers.contains(&"claude-studio-b"));
        assert!(!peers.contains(&"claude-studio-4d1a"));
        assert!(peers.contains(&"claude-alpha-1111"));
        assert!(peers.contains(&"claude-beta-2222"));
    }
}
