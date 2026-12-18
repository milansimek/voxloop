use super::{
    SynthesizeOptions, SynthesizedAudio, TtsBackendCatalog, TtsError, TtsProvider,
    estimate_duration_ms_from_text, normalize_encoded_audio_to_ogg_opus,
};
use async_trait::async_trait;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::env;
use std::sync::RwLock;
use std::time::{Duration, Instant};
use voxloop_core::{KOKORO_EN_VOICES, TtsModelInfo, VoicePreset};

fn build_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .expect("failed to build reqwest HTTP client")
}

fn require_env(name: &str) -> Result<String, TtsError> {
    env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| TtsError::Config(format!("missing required environment variable {name}")))
}

fn opt_env(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

// ---------------------------------------------------------------------------
// Fish Audio
// ---------------------------------------------------------------------------

pub struct FishAudioProvider {
    client: reqwest::Client,
    base_url: String,
    api_key: String,
    voice_id: Option<String>,
    model: String,
}

impl FishAudioProvider {
    pub fn new(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        voice_id: Option<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            client: build_http_client(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key: api_key.into(),
            voice_id,
            model: model.into(),
        }
    }

    pub fn from_env() -> Result<Self, TtsError> {
        let api_key = require_env("FISH_API_KEY")?;
        let voice_id = opt_env("FISH_VOICE_ID");
        let model = opt_env("FISH_MODEL").unwrap_or_else(|| "s3-pro".to_string());
        let base_url =
            opt_env("FISH_BASE_URL").unwrap_or_else(|| "https://api.fish.audio".to_string());
        Ok(Self::new(base_url, api_key, voice_id, model))
    }
}

#[derive(Serialize)]
struct FishTtsBody<'a> {
    text: &'a str,
    format: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reference_id: Option<&'a str>,
}

#[async_trait]
impl TtsProvider for FishAudioProvider {
    fn name(&self) -> &'static str {
        "fish_audio"
    }

    async fn synthesize(
        &self,
        text: &str,
        voice_id: &str,
        _lang: &str,
        _options: SynthesizeOptions<'_>,
    ) -> Result<SynthesizedAudio, TtsError> {
        let url = format!("{}/v1/tts", self.base_url);
        let resolved_ref = if !voice_id.is_empty() && !KOKORO_EN_VOICES.contains(&voice_id) {
            Some(voice_id)
        } else {
            self.voice_id.as_deref()
        };

        let body = FishTtsBody {
            text,
            format: "opus",
            reference_id: resolved_ref,
        };

        let resp = self
            .client
            .post(&url)
            .bearer_auth(&self.api_key)
            .header("model", &self.model)
            .json(&body)
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let err_body = resp.text().await.unwrap_or_default();
            return Err(TtsError::Upstream {
                status,
                body: err_body,
            });
        }

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .filter(|s| s.starts_with("audio/"))
            .unwrap_or("audio/ogg;codecs=opus")
            .to_string();
        let bytes = resp.bytes().await?.to_vec();
        let duration_ms = estimate_duration_ms_from_text(text);

        Ok(normalize_encoded_audio_to_ogg_opus(bytes, content_type, duration_ms).await)
    }
}

// ---------------------------------------------------------------------------
// Deepgram Aura-2
// ---------------------------------------------------------------------------

pub struct DeepgramProvider {
    client: reqwest::Client,
    base_url: String,
    api_key: String,
    model: String,
}

impl DeepgramProvider {
    pub fn new(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            client: build_http_client(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key: api_key.into(),
            model: model.into(),
        }
    }

    pub fn from_env() -> Result<Self, TtsError> {
        let api_key = require_env("DEEPGRAM_API_KEY")?;
        let model = opt_env("DEEPGRAM_MODEL").unwrap_or_else(|| "aura-2-thalia-en".to_string());
        let base_url =
            opt_env("DEEPGRAM_BASE_URL").unwrap_or_else(|| "https://api.deepgram.com".to_string());
        Ok(Self::new(base_url, api_key, model))
    }
}

#[derive(Serialize)]
struct DeepgramBody<'a> {
    text: &'a str,
}

#[async_trait]
impl TtsProvider for DeepgramProvider {
    fn name(&self) -> &'static str {
        "deepgram"
    }

    async fn synthesize(
        &self,
        text: &str,
        voice_id: &str,
        _lang: &str,
        _options: SynthesizeOptions<'_>,
    ) -> Result<SynthesizedAudio, TtsError> {
        let model = if !voice_id.is_empty() && voice_id.starts_with("aura-") {
            voice_id
        } else {
            self.model.as_str()
        };
        let url = format!("{}/v1/speak", self.base_url);

        let resp = self
            .client
            .post(&url)
            .query(&[
                ("model", model),
                ("encoding", "opus"),
                ("container", "ogg"),
            ])
            .header("Authorization", format!("Token {}", self.api_key))
            .json(&DeepgramBody { text })
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let err_body = resp.text().await.unwrap_or_default();
            return Err(TtsError::Upstream {
                status,
                body: err_body,
            });
        }

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .filter(|s| s.starts_with("audio/"))
            .unwrap_or("audio/ogg;codecs=opus")
            .to_string();
        let bytes = resp.bytes().await?.to_vec();
        let duration_ms = estimate_duration_ms_from_text(text);

        Ok(normalize_encoded_audio_to_ogg_opus(bytes, content_type, duration_ms).await)
    }
}

// ---------------------------------------------------------------------------
// OpenAI-compatible (/v1/audio/speech)
// ---------------------------------------------------------------------------

const OPENAI_COMPAT_CATALOG_TTL: Duration = Duration::from_secs(60);

#[derive(Clone)]
struct CachedOpenAiCatalog {
    fetched_at: Instant,
    catalog: TtsBackendCatalog,
}

pub struct OpenAiCompatProvider {
    client: reqwest::Client,
    base_url: String,
    api_key: Option<String>,
    active_model: RwLock<String>,
    default_voice: Option<String>,
    catalog_cache: tokio::sync::RwLock<Option<CachedOpenAiCatalog>>,
    catalog_ttl: Duration,
}

impl OpenAiCompatProvider {
    pub fn new(
        base_url: impl Into<String>,
        api_key: Option<String>,
        model: impl Into<String>,
        default_voice: Option<String>,
    ) -> Self {
        Self {
            client: build_http_client(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key,
            active_model: RwLock::new(model.into()),
            default_voice,
            catalog_cache: tokio::sync::RwLock::new(None),
            catalog_ttl: OPENAI_COMPAT_CATALOG_TTL,
        }
    }

    pub fn from_env() -> Result<Self, TtsError> {
        let base_url = require_env("TTS_BASE_URL")?;
        let api_key = opt_env("TTS_API_KEY");
        let model = opt_env("TTS_MODEL").unwrap_or_else(|| "hexgrad/Kokoro-82M".to_string());
        let default_voice = opt_env("TTS_VOICE");
        Ok(Self::new(base_url, api_key, model, default_voice))
    }

    fn current_model(&self) -> String {
        self.active_model
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn store_active_model(&self, model: String) {
        let mut guard = self
            .active_model
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = model;
    }
}

#[derive(Serialize)]
struct OpenAiSpeechBody<'a> {
    model: &'a str,
    input: &'a str,
    voice: &'a str,
    response_format: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    speed: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pause_preset: Option<&'a str>,
}

#[derive(Serialize)]
struct OpenAiSetModelBody<'a> {
    model_id: &'a str,
}

#[derive(Deserialize)]
struct OpenAiSetModelResponse {
    #[serde(default)]
    active_model: Option<String>,
}

#[derive(Deserialize)]
struct OpenAiVoicesEnvelope {
    #[serde(default)]
    voices: Vec<OpenAiVoiceEntry>,
    #[serde(default)]
    active_model: Option<String>,
    #[serde(default)]
    models: Vec<OpenAiModelEntry>,
}

#[derive(Deserialize)]
struct OpenAiModelEntry {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Deserialize)]
struct OpenAiVoiceEntry {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    accent: Option<String>,
    #[serde(default)]
    gender: Option<String>,
    #[serde(default)]
    tempo: Option<f32>,
    #[serde(default)]
    style_hint: Option<String>,
}

#[async_trait]
impl TtsProvider for OpenAiCompatProvider {
    fn name(&self) -> &'static str {
        "openai_compat"
    }

    fn supports_pause_preset(&self) -> bool {
        true
    }

    fn cache_namespace(&self) -> String {
        let active = self.current_model();
        if active.is_empty() {
            self.name().to_string()
        } else {
            format!("{}:{active}", self.name())
        }
    }

    async fn fetch_catalog(&self) -> Option<TtsBackendCatalog> {
        {
            let cache = self.catalog_cache.read().await;
            if let Some(ref cached) = *cache
                && cached.fetched_at.elapsed() < self.catalog_ttl
            {
                return Some(cached.catalog.clone());
            }
        }

        let url = format!("{}/v1/audio/voices", self.base_url);
        let mut req = self.client.get(&url).timeout(Duration::from_secs(3));
        if let Some(ref key) = self.api_key {
            req = req.bearer_auth(key);
        }

        let resp = req.send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }

        let parsed: OpenAiVoicesEnvelope = resp.json().await.ok()?;
        let active_model = parsed
            .active_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if let Some(ref active) = active_model {
            self.store_active_model(active.clone());
        }

        let models: Vec<TtsModelInfo> = parsed
            .models
            .into_iter()
            .filter_map(|entry| {
                let id = entry
                    .id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())?
                    .to_string();
                let label = entry
                    .label
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| id.clone());
                let description = entry
                    .description
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or_default()
                    .to_string();
                Some(TtsModelInfo {
                    id,
                    label,
                    description,
                })
            })
            .collect();

        let voices: Vec<VoicePreset> = parsed
            .voices
            .into_iter()
            .filter_map(|entry| {
                let id = entry
                    .id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        entry
                            .name
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                    })?
                    .to_string();
                let label = entry
                    .label
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| id.clone());
                let description = entry
                    .description
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or_default()
                    .to_string();
                let accent = entry
                    .accent
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or_default()
                    .to_string();
                let gender = entry
                    .gender
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or_default()
                    .to_string();
                let style_hint = entry
                    .style_hint
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                Some(VoicePreset {
                    id,
                    label,
                    description,
                    accent,
                    gender,
                    tempo: entry.tempo,
                    style_hint,
                })
            })
            .collect();

        if voices.is_empty() && active_model.is_none() && models.is_empty() {
            None
        } else {
            let catalog = TtsBackendCatalog {
                voices,
                active_model,
                models,
            };
            *self.catalog_cache.write().await = Some(CachedOpenAiCatalog {
                fetched_at: Instant::now(),
                catalog: catalog.clone(),
            });
            Some(catalog)
        }
    }

    async fn set_active_model(&self, model_id: &str) -> Result<String, TtsError> {
        let trimmed = model_id.trim();
        if trimmed.is_empty() {
            return Err(TtsError::Config("model_id must not be empty".to_string()));
        }

        let url = format!("{}/v1/audio/model", self.base_url);
        let mut req = self
            .client
            .post(&url)
            .timeout(Duration::from_secs(90))
            .json(&OpenAiSetModelBody { model_id: trimmed });
        if let Some(ref key) = self.api_key {
            req = req.bearer_auth(key);
        }

        let resp = req.send().await?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let err_body = resp.text().await.unwrap_or_default();
            return Err(TtsError::Upstream {
                status,
                body: err_body,
            });
        }

        let active = resp
            .json::<OpenAiSetModelResponse>()
            .await
            .ok()
            .and_then(|body| body.active_model)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| trimmed.to_string());

        self.store_active_model(active.clone());
        *self.catalog_cache.write().await = None;
        Ok(active)
    }

    async fn synthesize(
        &self,
        text: &str,
        voice_id: &str,
        _lang: &str,
        options: SynthesizeOptions<'_>,
    ) -> Result<SynthesizedAudio, TtsError> {
        let url = format!("{}/v1/audio/speech", self.base_url);
        let voice = if !voice_id.is_empty() {
            voice_id
        } else {
            self.default_voice.as_deref().unwrap_or("af_heart")
        };
        let clamped = if options.speed.is_finite() {
            options.speed.clamp(0.70, 1.60)
        } else {
            1.0
        };
        let speed_opt = if (clamped - 1.0).abs() > 0.005 {
            Some(clamped)
        } else {
            None
        };
        let pause_preset = options
            .pause_preset
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let active_model = self.current_model();
        let mut req = self.client.post(&url).json(&OpenAiSpeechBody {
            model: &active_model,
            input: text,
            voice,
            response_format: "opus",
            speed: speed_opt,
            pause_preset,
        });
        if let Some(ref key) = self.api_key {
            req = req.bearer_auth(key);
        }

        let resp = req.send().await?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let err_body = resp.text().await.unwrap_or_default();
            return Err(TtsError::Upstream {
                status,
                body: err_body,
            });
        }

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .filter(|s| s.starts_with("audio/"))
            .unwrap_or("audio/ogg;codecs=opus")
            .to_string();
        let bytes = resp.bytes().await?.to_vec();
        let duration_ms = estimate_duration_ms_from_text(text);

        Ok(normalize_encoded_audio_to_ogg_opus(bytes, content_type, duration_ms).await)
    }
}

// ---------------------------------------------------------------------------
// ElevenLabs
// ---------------------------------------------------------------------------

pub struct ElevenLabsProvider {
    client: reqwest::Client,
    base_url: String,
    api_key: String,
    model: String,
    default_voice_id: String,
}

impl ElevenLabsProvider {
    pub fn new(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        model: impl Into<String>,
        default_voice_id: impl Into<String>,
    ) -> Self {
        Self {
            client: build_http_client(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key: api_key.into(),
            model: model.into(),
            default_voice_id: default_voice_id.into(),
        }
    }

    pub fn from_env() -> Result<Self, TtsError> {
        let api_key = require_env("ELEVENLABS_API_KEY")?;
        let model =
            opt_env("ELEVENLABS_MODEL").unwrap_or_else(|| "eleven_flash_v2_5".to_string());
        let default_voice_id = opt_env("ELEVENLABS_VOICE_ID")
            .unwrap_or_else(|| "21m00Tcm4TlvDq8ikWAM".to_string());
        let base_url = opt_env("ELEVENLABS_BASE_URL")
            .unwrap_or_else(|| "https://api.elevenlabs.io".to_string());
        Ok(Self::new(base_url, api_key, model, default_voice_id))
    }
}

#[derive(Serialize)]
struct ElevenLabsBody<'a> {
    text: &'a str,
    model_id: &'a str,
}

#[async_trait]
impl TtsProvider for ElevenLabsProvider {
    fn name(&self) -> &'static str {
        "elevenlabs"
    }

    async fn synthesize(
        &self,
        text: &str,
        voice_id: &str,
        _lang: &str,
        _options: SynthesizeOptions<'_>,
    ) -> Result<SynthesizedAudio, TtsError> {
        let resolved_voice = if !voice_id.is_empty() && !KOKORO_EN_VOICES.contains(&voice_id) {
            voice_id
        } else {
            self.default_voice_id.as_str()
        };
        let url = format!(
            "{}/v1/text-to-speech/{resolved_voice}",
            self.base_url
        );

        let resp = self
            .client
            .post(&url)
            .query(&[("output_format", "opus_48000_64")])
            .header("xi-api-key", &self.api_key)
            .json(&ElevenLabsBody {
                text,
                model_id: &self.model,
            })
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let err_body = resp.text().await.unwrap_or_default();
            return Err(TtsError::Upstream {
                status,
                body: err_body,
            });
        }

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .filter(|s| s.starts_with("audio/"))
            .unwrap_or("audio/ogg;codecs=opus")
            .to_string();
        let bytes = resp.bytes().await?.to_vec();
        let duration_ms = estimate_duration_ms_from_text(text);

        Ok(normalize_encoded_audio_to_ogg_opus(bytes, content_type, duration_ms).await)
    }
}

// ---------------------------------------------------------------------------
// Google Cloud Text-to-Speech (Chirp 3: HD)
// ---------------------------------------------------------------------------

const GOOGLE_TTS_DEFAULT_BASE_URL: &str = "https://texttospeech.googleapis.com";
const GOOGLE_TTS_DEFAULT_VOICE: &str = "en-GB-Chirp3-HD-Charon";
const GOOGLE_TTS_DEFAULT_LANGUAGE_CODE: &str = "en-US";
const GOOGLE_TTS_DEFAULT_LOCALES: &[&str] = &["en-GB", "en-AU", "en-US", "nl-NL"];
const GOOGLE_CHIRP_MODEL_ID: &str = "chirp3-hd";
const GOOGLE_CHIRP_CATALOG_TTL: Duration = Duration::from_secs(6 * 60 * 60);
const GOOGLE_CHIRP_VOICES_TIMEOUT: Duration = Duration::from_secs(10);

/// Focused whole-word pronunciation aliases for genuinely mispronounced developer terms
/// (never combined with Google `custom_pronunciations`; emitted as SSML `<sub alias="...">`).
const GOOGLE_CHIRP_PRONUNCIATION_ALIASES: &[(&str, &str)] = &[
    ("sqlite", "sequel lite"),
    ("kwin", "K win"),
    ("evdev", "ev dev"),
    ("tauri", "tow-ree"),
    ("nginx", "engine X"),
    ("kubectl", "kube control"),
    ("ffmpeg", "F F em peg"),
    ("qwentts", "Q wen T T S"),
    ("qwen3", "Kwen 3"),
    ("qwen", "Kwen"),
    ("webkitgtk", "web kit G T K"),
    ("systemd", "system D"),
    ("dbus", "D bus"),
    ("rocm", "rock em"),
    ("gguf", "G G U F"),
    ("onnx", "on-ix"),
    ("toml", "tom-ul"),
    ("pwa", "P W A"),
    ("ptt", "P T T"),
    ("stt", "S T T"),
    ("sse", "S S E"),
];

#[derive(Debug, Clone, Copy)]
struct ChirpPauseTimings {
    sentence_ms: u16,
    clause_ms: u16,
}

fn chirp_pause_timings(pause_preset: Option<&str>) -> Option<ChirpPauseTimings> {
    match pause_preset?.trim().to_ascii_lowercase().as_str() {
        "brisk" => Some(ChirpPauseTimings {
            sentence_ms: 220,
            clause_ms: 140,
        }),
        "balanced" => Some(ChirpPauseTimings {
            sentence_ms: 320,
            clause_ms: 200,
        }),
        "studio" => Some(ChirpPauseTimings {
            sentence_ms: 420,
            clause_ms: 260,
        }),
        _ => None,
    }
}

fn is_explicit_ssml(trimmed: &str) -> bool {
    let Some(rest) = trimmed.strip_prefix("<speak") else {
        return false;
    };
    let starts_clean = rest
        .chars()
        .next()
        .is_some_and(|c| c == '>' || c.is_ascii_whitespace());
    starts_clean && trimmed.ends_with("</speak>")
}

fn xml_escape_char(out: &mut String, ch: char) {
    match ch {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '"' => out.push_str("&quot;"),
        '\'' => out.push_str("&apos;"),
        _ => out.push(ch),
    }
}

fn xml_escape_str(out: &mut String, s: &str) {
    for ch in s.chars() {
        xml_escape_char(out, ch);
    }
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn is_closing_delimiter(ch: char) -> bool {
    matches!(ch, '"' | '\'' | ')' | ']' | '”' | '’')
}

fn lookup_chirp_pronunciation_alias(word: &str) -> Option<&'static str> {
    GOOGLE_CHIRP_PRONUNCIATION_ALIASES
        .iter()
        .find(|(term, _)| word.eq_ignore_ascii_case(term))
        .map(|(_, alias)| *alias)
}

fn is_protected_abbreviation_before_dot(text: &str, dot_idx: usize) -> bool {
    let prefix = &text[..dot_idx];
    let token_start = prefix
        .char_indices()
        .rev()
        .find(|&(_, c)| !(c.is_ascii_alphabetic() || c == '.'))
        .map(|(idx, c)| idx + c.len_utf8())
        .unwrap_or(0);
    let token = &prefix[token_start..];
    matches!(
        token.to_ascii_lowercase().as_str(),
        "dr" | "mr" | "mrs" | "ms" | "prof" | "sr" | "jr" | "vs" | "e.g" | "i.e"
    )
}

/// Build Google Cloud Chirp 3: HD synchronous synthesis input (`input.text` vs `input.ssml`).
///
/// - Explicit `<speak>...</speak>` documents pass through verbatim as `input.ssml`.
/// - Otherwise applies case-insensitive whole-word dev-jargon `<sub alias="...">` tags and
///   optional native `<break time="...ms"/>` pauses for `brisk` / `balanced` / `studio`.
/// - Falls back to plain `input.text` with zero XML overhead when neither is triggered.
pub fn build_google_chirp_input(text: &str, pause_preset: Option<&str>) -> GoogleSynthesisInput {
    use std::fmt::Write as _;

    let trimmed = text.trim();
    if is_explicit_ssml(trimmed) {
        return GoogleSynthesisInput::Ssml {
            ssml: trimmed.to_string(),
        };
    }

    let pause_timings = chirp_pause_timings(pause_preset);
    let mut body = String::with_capacity(text.len() + 32);
    let mut used_ssml = false;
    let mut idx = 0;

    while idx < text.len() {
        let rest = &text[idx..];
        let Some(ch) = rest.chars().next() else {
            break;
        };

        if is_word_char(ch) {
            let word_len = rest
                .char_indices()
                .find(|&(_, c)| !is_word_char(c))
                .map(|(offset, _)| offset)
                .unwrap_or(rest.len());
            let word = &rest[..word_len];
            if let Some(alias) = lookup_chirp_pronunciation_alias(word) {
                body.push_str("<sub alias=\"");
                body.push_str(alias);
                body.push_str("\">");
                xml_escape_str(&mut body, word);
                body.push_str("</sub>");
                used_ssml = true;
            } else {
                xml_escape_str(&mut body, word);
            }
            idx += word_len;
            continue;
        }

        let next_idx = idx + ch.len_utf8();
        xml_escape_char(&mut body, ch);

        if let Some(timings) = pause_timings {
            match ch {
                '.' | '!' | '?' => {
                    let is_ellipsis_dot = ch == '.'
                        && (text[..idx].ends_with('.') || text[next_idx..].starts_with('.'));
                    let is_abbrev = ch == '.' && is_protected_abbreviation_before_dot(text, idx);

                    if !is_ellipsis_dot && !is_abbrev {
                        let tail = &text[next_idx..];
                        let closers_len = tail
                            .char_indices()
                            .find(|&(_, c)| !is_closing_delimiter(c))
                            .map(|(offset, _)| offset)
                            .unwrap_or(tail.len());
                        let after_closers = &tail[closers_len..];
                        if after_closers.starts_with(char::is_whitespace)
                            && !after_closers.trim().is_empty()
                        {
                            xml_escape_str(&mut body, &tail[..closers_len]);
                            let _ = write!(&mut body, "<break time=\"{}ms\"/>", timings.sentence_ms);
                            used_ssml = true;
                            idx = next_idx + closers_len;
                            continue;
                        }
                    }
                }
                ':' | ';' => {
                    let after = &text[next_idx..];
                    if after.starts_with(char::is_whitespace) && !after.trim().is_empty() {
                        let _ = write!(&mut body, "<break time=\"{}ms\"/>", timings.clause_ms);
                        used_ssml = true;
                    }
                }
                _ => {}
            }
        }

        idx = next_idx;
    }

    if used_ssml {
        GoogleSynthesisInput::Ssml {
            ssml: format!("<speak>{body}</speak>"),
        }
    } else {
        GoogleSynthesisInput::Text {
            text: text.to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum GoogleTtsAuth {
    ApiKey(String),
    AccessToken(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoogleLocaleFilter {
    All,
    Locales(Vec<String>),
}

impl Default for GoogleLocaleFilter {
    fn default() -> Self {
        Self::Locales(
            GOOGLE_TTS_DEFAULT_LOCALES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
        )
    }
}

impl GoogleLocaleFilter {
    pub fn parse(raw: &str) -> Self {
        let mut locales = Vec::new();
        let mut seen = HashSet::new();
        for token in raw.split(',') {
            let trimmed = token.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed == "*" || trimmed.eq_ignore_ascii_case("all") {
                return Self::All;
            }
            let normalized = normalize_bcp47_locale(trimmed);
            let key = normalized.to_ascii_lowercase();
            if seen.insert(key) {
                locales.push(normalized);
            }
        }
        if locales.is_empty() {
            Self::default()
        } else {
            Self::Locales(locales)
        }
    }

    fn matches(&self, bcp47: &str) -> bool {
        match self {
            Self::All => true,
            Self::Locales(allowed) => allowed.iter().any(|loc| loc.eq_ignore_ascii_case(bcp47)),
        }
    }

    fn fallback_locales(&self) -> Vec<String> {
        match self {
            Self::All => GOOGLE_TTS_DEFAULT_LOCALES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            Self::Locales(locales) => locales.clone(),
        }
    }
}

struct CachedGoogleVoices {
    fetched_at: Instant,
    voices: Vec<VoicePreset>,
}

pub struct GoogleChirpProvider {
    client: reqwest::Client,
    base_url: String,
    auth: GoogleTtsAuth,
    quota_project: Option<String>,
    default_voice: String,
    default_language_code: String,
    locales: GoogleLocaleFilter,
    catalog_ttl: Duration,
    voices_cache: tokio::sync::RwLock<Option<CachedGoogleVoices>>,
}

impl GoogleChirpProvider {
    pub fn new(
        base_url: impl Into<String>,
        auth: GoogleTtsAuth,
        quota_project: Option<String>,
        default_voice: impl Into<String>,
        default_language_code: impl Into<String>,
    ) -> Self {
        Self {
            client: build_http_client(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            auth,
            quota_project: quota_project
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            default_voice: default_voice.into(),
            default_language_code: default_language_code.into(),
            locales: GoogleLocaleFilter::default(),
            catalog_ttl: GOOGLE_CHIRP_CATALOG_TTL,
            voices_cache: tokio::sync::RwLock::new(None),
        }
    }

    pub fn with_locales(mut self, locales: impl AsRef<str>) -> Self {
        self.locales = GoogleLocaleFilter::parse(locales.as_ref());
        self
    }

    pub fn from_env_if_configured() -> Option<Self> {
        Self::from_env_lookup(opt_env)
    }

    fn from_env_lookup(lookup: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let auth = if let Some(api_key) = lookup("GOOGLE_TTS_API_KEY") {
            GoogleTtsAuth::ApiKey(api_key)
        } else if let Some(access_token) = lookup("GOOGLE_TTS_ACCESS_TOKEN") {
            GoogleTtsAuth::AccessToken(access_token)
        } else {
            return None;
        };

        let quota_project = lookup("GOOGLE_TTS_QUOTA_PROJECT");
        let default_voice = lookup("GOOGLE_TTS_VOICE")
            .unwrap_or_else(|| GOOGLE_TTS_DEFAULT_VOICE.to_string());
        let default_language_code = lookup("GOOGLE_TTS_LANGUAGE_CODE")
            .unwrap_or_else(|| GOOGLE_TTS_DEFAULT_LANGUAGE_CODE.to_string());
        let base_url = lookup("GOOGLE_TTS_BASE_URL")
            .unwrap_or_else(|| GOOGLE_TTS_DEFAULT_BASE_URL.to_string());

        let provider = Self::new(
            base_url,
            auth,
            quota_project,
            default_voice,
            default_language_code,
        );
        let provider = match lookup("GOOGLE_TTS_LOCALES") {
            Some(locales) => provider.with_locales(locales),
            None => provider,
        };
        Some(provider)
    }

    pub fn from_env() -> Result<Self, TtsError> {
        Self::from_env_if_configured().ok_or_else(|| {
            TtsError::Config(
                "missing required environment variable GOOGLE_TTS_API_KEY (or GOOGLE_TTS_ACCESS_TOKEN)"
                    .to_string(),
            )
        })
    }

    fn apply_auth_headers(&self, mut req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.auth {
            GoogleTtsAuth::ApiKey(key) => {
                req = req.header("x-goog-api-key", key);
            }
            GoogleTtsAuth::AccessToken(token) => {
                req = req.bearer_auth(token);
            }
        }
        if let Some(ref quota_project) = self.quota_project {
            req = req.header("x-goog-user-project", quota_project);
        }
        req
    }

    fn catalog_from_voices(voices: Vec<VoicePreset>) -> TtsBackendCatalog {
        TtsBackendCatalog {
            voices,
            active_model: Some(GOOGLE_CHIRP_MODEL_ID.to_string()),
            models: vec![TtsModelInfo {
                id: GOOGLE_CHIRP_MODEL_ID.to_string(),
                label: "Chirp 3: HD".to_string(),
                description: "Google Cloud Chirp 3: HD generative voices (Ogg/Opus)".to_string(),
            }],
        }
    }

    async fn fetch_live_voices(&self) -> Result<Vec<VoicePreset>, String> {
        let url = format!("{}/v1/voices", self.base_url);
        let req = self.apply_auth_headers(
            self.client
                .get(&url)
                .timeout(GOOGLE_CHIRP_VOICES_TIMEOUT),
        );

        let resp = req
            .send()
            .await
            .map_err(|e| format!("request to {url} failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let err_body = resp.text().await.unwrap_or_default();
            return Err(format!("HTTP {status}: {err_body}"));
        }

        let parsed: GoogleVoicesResponse = resp
            .json()
            .await
            .map_err(|e| format!("failed to decode /v1/voices JSON: {e}"))?;

        let mut presets = Vec::new();
        let mut seen = HashSet::new();

        for entry in parsed.voices {
            let name = entry.name.trim();
            if name.is_empty() {
                continue;
            }
            let Some(speaker) = extract_chirp3_speaker(name) else {
                continue;
            };

            let primary_locale_raw = entry
                .language_codes
                .first()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| derive_google_language_code(name, ""));
            if primary_locale_raw.is_empty() {
                continue;
            }
            let primary_locale = normalize_bcp47_locale(&primary_locale_raw);
            if !self.locales.matches(&primary_locale) {
                continue;
            }
            if !seen.insert(name.to_string()) {
                continue;
            }

            let gender = map_google_ssml_gender(&entry.ssml_gender);
            presets.push(build_google_chirp_preset(
                name.to_string(),
                &primary_locale,
                speaker,
                gender,
            ));
        }

        if presets.is_empty() {
            return Err("no matching Chirp 3: HD voices returned by /v1/voices".to_string());
        }

        sort_google_chirp_presets(&mut presets);
        Ok(presets)
    }
}

pub use voxloop_core::is_google_chirp_voice;

/// Extract a BCP-47 `languageCode` prefix from a Google Cloud TTS voice name
/// (e.g. `en-GB-Chirp3-HD-Charon` -> `en-GB`, `cmn-Hans-CN-Chirp3-HD-Puck` -> `cmn-Hans-CN`).
pub fn derive_google_language_code(voice_name: &str, fallback: &str) -> String {
    let parts: Vec<&str> = voice_name.trim().split('-').collect();
    if parts.len() >= 3
        && (2..=3).contains(&parts[0].len())
        && parts[0].chars().all(|c| c.is_ascii_alphabetic())
    {
        let lang = parts[0].to_ascii_lowercase();
        if parts.len() >= 4
            && parts[1].len() == 4
            && parts[1].chars().all(|c| c.is_ascii_alphabetic())
            && parts[2].len() == 2
            && parts[2].chars().all(|c| c.is_ascii_alphabetic())
        {
            let mut script_chars = parts[1].chars();
            let script = match script_chars.next() {
                Some(first) => format!(
                    "{}{}",
                    first.to_ascii_uppercase(),
                    script_chars.as_str().to_ascii_lowercase()
                ),
                None => String::new(),
            };
            let region = parts[2].to_ascii_uppercase();
            return format!("{lang}-{script}-{region}");
        }

        let region_is_alpha =
            parts[1].len() == 2 && parts[1].chars().all(|c| c.is_ascii_alphabetic());
        let region_is_numeric =
            parts[1].len() == 3 && parts[1].chars().all(|c| c.is_ascii_digit());
        if region_is_alpha || region_is_numeric {
            return format!("{lang}-{}", parts[1].to_ascii_uppercase());
        }
    }

    let trimmed_fallback = fallback.trim();
    if trimmed_fallback.is_empty() {
        GOOGLE_TTS_DEFAULT_LANGUAGE_CODE.to_string()
    } else {
        trimmed_fallback.to_string()
    }
}

fn normalize_bcp47_locale(raw: &str) -> String {
    let trimmed = raw.trim();
    let parts: Vec<&str> = trimmed.split('-').collect();
    if parts.len() == 3
        && (2..=3).contains(&parts[0].len())
        && parts[0].chars().all(|c| c.is_ascii_alphabetic())
        && parts[1].len() == 4
        && parts[1].chars().all(|c| c.is_ascii_alphabetic())
        && (parts[2].len() == 2 || parts[2].len() == 3)
    {
        let lang = parts[0].to_ascii_lowercase();
        let mut script_chars = parts[1].chars();
        let script = match script_chars.next() {
            Some(first) => format!(
                "{}{}",
                first.to_ascii_uppercase(),
                script_chars.as_str().to_ascii_lowercase()
            ),
            None => String::new(),
        };
        let region = parts[2].to_ascii_uppercase();
        return format!("{lang}-{script}-{region}");
    }
    if parts.len() == 2
        && (2..=3).contains(&parts[0].len())
        && parts[0].chars().all(|c| c.is_ascii_alphabetic())
        && !parts[1].is_empty()
    {
        return format!(
            "{}-{}",
            parts[0].to_ascii_lowercase(),
            parts[1].to_ascii_uppercase()
        );
    }
    trimmed.to_string()
}

fn extract_chirp3_speaker(voice_name: &str) -> Option<&str> {
    const MARKER: &str = "-chirp3-hd-";
    let trimmed = voice_name.trim();
    let lower = trimmed.to_ascii_lowercase();
    let idx = lower.find(MARKER)?;
    let speaker = trimmed[idx + MARKER.len()..].trim();
    if speaker.is_empty() {
        None
    } else {
        Some(speaker)
    }
}

fn map_google_ssml_gender(ssml_gender: &str) -> &'static str {
    match ssml_gender.trim().to_ascii_uppercase().as_str() {
        "MALE" => "male",
        "FEMALE" => "female",
        _ => "neutral",
    }
}

pub fn google_locale_to_accent(bcp47: &str) -> String {
    let normalized = normalize_bcp47_locale(bcp47);
    match normalized.to_ascii_lowercase().as_str() {
        "en-gb" => "UK".to_string(),
        "en-au" => "AU".to_string(),
        "en-us" => "US".to_string(),
        "en-in" => "IN".to_string(),
        "nl-nl" | "nl-be" => "NL".to_string(),
        _ => {
            let parts: Vec<&str> = normalized.split('-').collect();
            if parts.len() >= 3 && !parts[2].is_empty() {
                parts[2].to_ascii_uppercase()
            } else if parts.len() >= 2 && !parts[1].is_empty() {
                parts[1].to_ascii_uppercase()
            } else {
                normalized.to_ascii_uppercase()
            }
        }
    }
}

fn google_locale_demonym(bcp47: &str) -> String {
    let normalized = normalize_bcp47_locale(bcp47);
    match normalized.to_ascii_lowercase().as_str() {
        "en-gb" => "British".to_string(),
        "en-au" => "Australian".to_string(),
        "en-us" => "American".to_string(),
        "en-in" => "Indian English".to_string(),
        "nl-nl" => "Dutch".to_string(),
        "nl-be" => "Flemish Dutch".to_string(),
        "de-de" => "German".to_string(),
        "fr-fr" => "French".to_string(),
        "fr-ca" => "Canadian French".to_string(),
        "es-es" => "Spanish".to_string(),
        "es-us" => "US Spanish".to_string(),
        "it-it" => "Italian".to_string(),
        "pt-br" => "Brazilian Portuguese".to_string(),
        "ja-jp" => "Japanese".to_string(),
        "ko-kr" => "Korean".to_string(),
        _ => normalized,
    }
}

fn accent_sort_rank(accent: &str) -> u8 {
    match accent {
        "UK" => 0,
        "AU" => 1,
        "US" => 2,
        "NL" => 3,
        _ => 4,
    }
}

struct ChirpVoiceSpec {
    speaker: &'static str,
    gender: &'static str,
    style: &'static str,
}

/// All 30 official Google Cloud Chirp 3: HD generative speakers (alphabetical).
const CHIRP3_VOICES: &[ChirpVoiceSpec] = &[
    ChirpVoiceSpec {
        speaker: "Achernar",
        gender: "female",
        style: "Soft, calm",
    },
    ChirpVoiceSpec {
        speaker: "Achird",
        gender: "male",
        style: "Friendly, approachable",
    },
    ChirpVoiceSpec {
        speaker: "Algenib",
        gender: "male",
        style: "Gravelly, resonant",
    },
    ChirpVoiceSpec {
        speaker: "Algieba",
        gender: "male",
        style: "Smooth, composed",
    },
    ChirpVoiceSpec {
        speaker: "Alnilam",
        gender: "male",
        style: "Firm, grounded",
    },
    ChirpVoiceSpec {
        speaker: "Aoede",
        gender: "female",
        style: "Breezy, natural",
    },
    ChirpVoiceSpec {
        speaker: "Autonoe",
        gender: "female",
        style: "Bright, expressive",
    },
    ChirpVoiceSpec {
        speaker: "Callirrhoe",
        gender: "female",
        style: "Easy-going, relaxed",
    },
    ChirpVoiceSpec {
        speaker: "Charon",
        gender: "male",
        style: "Informative, steady",
    },
    ChirpVoiceSpec {
        speaker: "Despina",
        gender: "female",
        style: "Smooth, warm",
    },
    ChirpVoiceSpec {
        speaker: "Enceladus",
        gender: "male",
        style: "Breathy, intimate",
    },
    ChirpVoiceSpec {
        speaker: "Erinome",
        gender: "female",
        style: "Clear, articulate",
    },
    ChirpVoiceSpec {
        speaker: "Fenrir",
        gender: "male",
        style: "Excitable, energetic",
    },
    ChirpVoiceSpec {
        speaker: "Gacrux",
        gender: "female",
        style: "Mature, poised",
    },
    ChirpVoiceSpec {
        speaker: "Iapetus",
        gender: "male",
        style: "Clear, direct",
    },
    ChirpVoiceSpec {
        speaker: "Kore",
        gender: "female",
        style: "Firm, articulate",
    },
    ChirpVoiceSpec {
        speaker: "Laomedeia",
        gender: "female",
        style: "Upbeat, lively",
    },
    ChirpVoiceSpec {
        speaker: "Leda",
        gender: "female",
        style: "Youthful, clear",
    },
    ChirpVoiceSpec {
        speaker: "Orus",
        gender: "male",
        style: "Firm, authoritative",
    },
    ChirpVoiceSpec {
        speaker: "Puck",
        gender: "male",
        style: "Upbeat, lively",
    },
    ChirpVoiceSpec {
        speaker: "Pulcherrima",
        gender: "female",
        style: "Forward, confident",
    },
    ChirpVoiceSpec {
        speaker: "Rasalgethi",
        gender: "male",
        style: "Informative, measured",
    },
    ChirpVoiceSpec {
        speaker: "Sadachbia",
        gender: "male",
        style: "Lively, animated",
    },
    ChirpVoiceSpec {
        speaker: "Sadaltager",
        gender: "male",
        style: "Knowledgeable, assured",
    },
    ChirpVoiceSpec {
        speaker: "Schedar",
        gender: "male",
        style: "Even, balanced",
    },
    ChirpVoiceSpec {
        speaker: "Sulafat",
        gender: "female",
        style: "Warm, welcoming",
    },
    ChirpVoiceSpec {
        speaker: "Umbriel",
        gender: "male",
        style: "Easy-going, mellow",
    },
    ChirpVoiceSpec {
        speaker: "Vindemiatrix",
        gender: "female",
        style: "Gentle, soothing",
    },
    ChirpVoiceSpec {
        speaker: "Zephyr",
        gender: "female",
        style: "Bright, conversational",
    },
    ChirpVoiceSpec {
        speaker: "Zubenelgenubi",
        gender: "male",
        style: "Casual, conversational",
    },
];

fn lookup_chirp3_speaker(speaker: &str) -> Option<&'static ChirpVoiceSpec> {
    CHIRP3_VOICES
        .iter()
        .find(|spec| spec.speaker.eq_ignore_ascii_case(speaker))
}

fn build_google_chirp_preset(
    id: String,
    bcp47: &str,
    speaker: &str,
    gender: &str,
) -> VoicePreset {
    let accent = google_locale_to_accent(bcp47);
    let demonym = google_locale_demonym(bcp47);
    let description = match lookup_chirp3_speaker(speaker) {
        Some(spec) => format!("Chirp 3 HD · {} {} {} voice", spec.style, demonym, gender),
        None => format!("Chirp 3 HD · Natural {} {} voice", demonym, gender),
    };
    VoicePreset {
        id,
        label: format!("{speaker} ({accent} · Chirp 3 HD)"),
        description,
        accent,
        gender: gender.to_string(),
        tempo: None,
        style_hint: None,
    }
}

fn sort_google_chirp_presets(presets: &mut [VoicePreset]) {
    presets.sort_by(|a, b| {
        let a_speaker = extract_chirp3_speaker(&a.id).unwrap_or(&a.label);
        let b_speaker = extract_chirp3_speaker(&b.id).unwrap_or(&b.label);
        accent_sort_rank(&a.accent)
            .cmp(&accent_sort_rank(&b.accent))
            .then_with(|| a.accent.cmp(&b.accent))
            .then_with(|| {
                a_speaker
                    .to_ascii_lowercase()
                    .cmp(&b_speaker.to_ascii_lowercase())
            })
            .then_with(|| a.id.cmp(&b.id))
    });
}

fn curated_google_chirp_presets_for_locales(filter: &GoogleLocaleFilter) -> Vec<VoicePreset> {
    let locales = filter.fallback_locales();
    let mut presets = Vec::with_capacity(locales.len() * CHIRP3_VOICES.len());
    for locale in locales {
        for voice in CHIRP3_VOICES {
            presets.push(build_google_chirp_preset(
                format!("{locale}-Chirp3-HD-{}", voice.speaker),
                &locale,
                voice.speaker,
                voice.gender,
            ));
        }
    }
    sort_google_chirp_presets(&mut presets);
    presets
}

pub fn curated_google_chirp_presets() -> Vec<VoicePreset> {
    curated_google_chirp_presets_for_locales(&GoogleLocaleFilter::default())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoogleVoicesResponse {
    #[serde(default)]
    voices: Vec<GoogleVoiceEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoogleVoiceEntry {
    #[serde(default)]
    language_codes: Vec<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    ssml_gender: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GoogleSynthesizeRequest<'a> {
    input: GoogleSynthesisInput,
    voice: GoogleVoiceSelection<'a>,
    audio_config: GoogleAudioConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum GoogleSynthesisInput {
    Text { text: String },
    Ssml { ssml: String },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GoogleVoiceSelection<'a> {
    language_code: &'a str,
    name: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GoogleAudioConfig {
    audio_encoding: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    speaking_rate: Option<f32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoogleSynthesizeResponse {
    audio_content: String,
}

#[async_trait]
impl TtsProvider for GoogleChirpProvider {
    fn name(&self) -> &'static str {
        "google_chirp"
    }

    fn owns_voice(&self, voice_id: &str) -> bool {
        is_google_chirp_voice(voice_id)
    }

    fn supports_pause_preset(&self) -> bool {
        true
    }

    fn cache_namespace(&self) -> String {
        format!("{}:{GOOGLE_CHIRP_MODEL_ID}", self.name())
    }

    fn model_preview_namespace_for_voice(
        &self,
        _voice_id: &str,
        _model_id: &str,
    ) -> Option<String> {
        None
    }

    async fn fetch_catalog(&self) -> Option<TtsBackendCatalog> {
        {
            let cache = self.voices_cache.read().await;
            if let Some(ref cached) = *cache {
                if cached.fetched_at.elapsed() < self.catalog_ttl {
                    return Some(Self::catalog_from_voices(cached.voices.clone()));
                }
            }
        }

        let voices = match self.fetch_live_voices().await {
            Ok(live_voices) => {
                let mut cache = self.voices_cache.write().await;
                *cache = Some(CachedGoogleVoices {
                    fetched_at: Instant::now(),
                    voices: live_voices.clone(),
                });
                live_voices
            }
            Err(reason) => {
                tracing::warn!(
                    error = %reason,
                    "Google Cloud TTS /v1/voices unavailable; falling back to built-in 30-speaker Chirp 3: HD catalog"
                );
                curated_google_chirp_presets_for_locales(&self.locales)
            }
        };

        Some(Self::catalog_from_voices(voices))
    }

    async fn synthesize(
        &self,
        text: &str,
        voice_id: &str,
        _lang: &str,
        options: SynthesizeOptions<'_>,
    ) -> Result<SynthesizedAudio, TtsError> {
        let trimmed_voice = voice_id.trim();
        let resolved_voice =
            if !trimmed_voice.is_empty() && !KOKORO_EN_VOICES.contains(&trimmed_voice) {
                trimmed_voice
            } else {
                self.default_voice.as_str()
            };
        let language_code =
            derive_google_language_code(resolved_voice, &self.default_language_code);

        let clamped = if options.speed.is_finite() {
            options.speed.clamp(0.25, 4.0)
        } else {
            1.0
        };
        let speaking_rate = if (clamped - 1.0).abs() > 0.005 {
            Some(clamped)
        } else {
            None
        };

        let input = build_google_chirp_input(text, options.pause_preset);
        let url = format!("{}/v1/text:synthesize", self.base_url);
        let req = self.apply_auth_headers(self.client.post(&url).json(&GoogleSynthesizeRequest {
            input,
            voice: GoogleVoiceSelection {
                language_code: &language_code,
                name: resolved_voice,
            },
            audio_config: GoogleAudioConfig {
                audio_encoding: "OGG_OPUS",
                speaking_rate,
            },
        }));

        let resp = req.send().await?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let err_body = resp.text().await.unwrap_or_default();
            return Err(TtsError::Upstream {
                status,
                body: err_body,
            });
        }

        let parsed: GoogleSynthesizeResponse = resp.json().await?;
        let trimmed_b64 = parsed.audio_content.trim();
        if trimmed_b64.is_empty() {
            return Err(TtsError::Encode(
                "Google Cloud TTS returned empty audioContent".to_string(),
            ));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(trimmed_b64)
            .map_err(|e| {
                TtsError::Encode(format!(
                    "failed to decode Google Cloud TTS base64 audioContent: {e}"
                ))
            })?;
        if bytes.is_empty() {
            return Err(TtsError::Encode(
                "Google Cloud TTS decoded audioContent was empty".to_string(),
            ));
        }

        let duration_ms = estimate_duration_ms_from_text(text);
        Ok(normalize_encoded_audio_to_ogg_opus(
            bytes,
            "audio/ogg;codecs=opus".to_string(),
            duration_ms,
        )
        .await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde_json::{Value, json};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;

    #[derive(Default)]
    struct CapturedRequest {
        api_key: Option<String>,
        authorization: Option<String>,
        quota_project: Option<String>,
        body: Option<Value>,
    }

    #[derive(Clone)]
    struct MockGoogleState {
        captured: Arc<Mutex<Option<CapturedRequest>>>,
        response_status: StatusCode,
        response_body: Value,
    }

    #[derive(Clone)]
    struct MockVoicesState {
        hits: Arc<AtomicUsize>,
        captured_headers: Arc<Mutex<Option<CapturedRequest>>>,
        status: StatusCode,
        body: Value,
    }

    async fn mock_google_synthesize(
        State(state): State<MockGoogleState>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> (StatusCode, Json<Value>) {
        let header_str = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        let req = CapturedRequest {
            api_key: header_str("x-goog-api-key"),
            authorization: header_str("authorization"),
            quota_project: header_str("x-goog-user-project"),
            body: Some(body),
        };
        *state.captured.lock().unwrap() = Some(req);
        (state.response_status, Json(state.response_body.clone()))
    }

    async fn mock_google_voices(
        State(state): State<MockVoicesState>,
        headers: HeaderMap,
    ) -> (StatusCode, Json<Value>) {
        state.hits.fetch_add(1, Ordering::SeqCst);
        let header_str = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        *state.captured_headers.lock().unwrap() = Some(CapturedRequest {
            api_key: header_str("x-goog-api-key"),
            authorization: header_str("authorization"),
            quota_project: header_str("x-goog-user-project"),
            body: None,
        });
        (state.status, Json(state.body.clone()))
    }

    async fn spawn_mock_google_server(
        response_status: StatusCode,
        response_body: Value,
    ) -> (String, Arc<Mutex<Option<CapturedRequest>>>) {
        let captured = Arc::new(Mutex::new(None));
        let state = MockGoogleState {
            captured: Arc::clone(&captured),
            response_status,
            response_body,
        };
        let app = Router::new()
            .route("/v1/text:synthesize", post(mock_google_synthesize))
            .with_state(state);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), captured)
    }

    async fn spawn_mock_voices_server(
        status: StatusCode,
        body: Value,
    ) -> (
        String,
        Arc<AtomicUsize>,
        Arc<Mutex<Option<CapturedRequest>>>,
    ) {
        let hits = Arc::new(AtomicUsize::new(0));
        let captured_headers = Arc::new(Mutex::new(None));
        let state = MockVoicesState {
            hits: Arc::clone(&hits),
            captured_headers: Arc::clone(&captured_headers),
            status,
            body,
        };
        let app = Router::new()
            .route("/v1/voices", get(mock_google_voices))
            .with_state(state);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), hits, captured_headers)
    }

    #[test]
    fn google_chirp_derives_language_code_from_voice_id() {
        assert_eq!(
            derive_google_language_code("en-GB-Chirp3-HD-Charon", "en-US"),
            "en-GB"
        );
        assert_eq!(
            derive_google_language_code("nl-NL-Chirp3-HD-Kore", "en-US"),
            "nl-NL"
        );
        assert_eq!(
            derive_google_language_code("en-AU-Chirp3-HD-Orus", "en-US"),
            "en-AU"
        );
        assert_eq!(
            derive_google_language_code("en-US-Chirp3-HD-Aoede", "en-GB"),
            "en-US"
        );
        assert_eq!(
            derive_google_language_code("es-419-Chirp3-HD-Puck", "en-US"),
            "es-419"
        );
        assert_eq!(
            derive_google_language_code("cmn-Hans-CN-Chirp3-HD-Fenrir", "en-US"),
            "cmn-Hans-CN"
        );
        assert_eq!(
            derive_google_language_code("en-gb-Chirp3-HD-Leda", "en-US"),
            "en-GB"
        );
        assert_eq!(
            derive_google_language_code("custom-voice", "en-US"),
            "en-US"
        );
        assert_eq!(derive_google_language_code("", "nl-NL"), "nl-NL");
    }

    #[tokio::test]
    async fn google_chirp_catalog_fallback_exposes_all_30_speakers_per_locale() {
        // Mock server returns 404 for /v1/voices -> clean fallback to full 30-speaker curated list
        let (base_url, hits, _) =
            spawn_mock_voices_server(StatusCode::NOT_FOUND, json!({ "error": "not found" })).await;

        let provider = GoogleChirpProvider::new(
            base_url,
            GoogleTtsAuth::ApiKey("test-key".to_string()),
            None,
            GOOGLE_TTS_DEFAULT_VOICE,
            GOOGLE_TTS_DEFAULT_LANGUAGE_CODE,
        );

        assert_eq!(provider.name(), "google_chirp");
        assert_eq!(provider.cache_namespace(), "google_chirp:chirp3-hd");

        let catalog = provider.fetch_catalog().await.expect("catalog expected");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(catalog.active_model.as_deref(), Some("chirp3-hd"));
        assert_eq!(catalog.models.len(), 1);
        assert_eq!(catalog.voices.len(), 120);

        let expected_speakers = [
            "Achernar",
            "Achird",
            "Algenib",
            "Algieba",
            "Alnilam",
            "Aoede",
            "Autonoe",
            "Callirrhoe",
            "Charon",
            "Despina",
            "Enceladus",
            "Erinome",
            "Fenrir",
            "Gacrux",
            "Iapetus",
            "Kore",
            "Laomedeia",
            "Leda",
            "Orus",
            "Puck",
            "Pulcherrima",
            "Rasalgethi",
            "Sadachbia",
            "Sadaltager",
            "Schedar",
            "Sulafat",
            "Umbriel",
            "Vindemiatrix",
            "Zephyr",
            "Zubenelgenubi",
        ];

        // Accents appear in exact priority order: UK, AU, US, NL (30 speakers each, sorted A-Z)
        for (idx, accent) in ["UK", "AU", "US", "NL"].iter().enumerate() {
            let slice = &catalog.voices[idx * 30..(idx + 1) * 30];
            assert!(
                slice.iter().all(|v| v.accent == *accent),
                "expected contiguous 30 voices for accent {accent}"
            );
            let speakers: Vec<&str> = slice
                .iter()
                .map(|v| extract_chirp3_speaker(&v.id).expect("chirp3 speaker"))
                .collect();
            assert_eq!(
                speakers, expected_speakers,
                "speakers for accent {accent} must include all 30 official voices in A-Z order"
            );
            assert_eq!(slice.iter().filter(|v| v.gender == "male").count(), 16);
            assert_eq!(slice.iter().filter(|v| v.gender == "female").count(), 14);
        }

        for preset in &catalog.voices {
            assert!(preset.id.contains("-Chirp3-HD-"));
            assert!(preset.label.contains("Chirp 3 HD"));
            assert!(preset.description.starts_with("Chirp 3 HD · "));
        }
    }

    #[tokio::test]
    async fn google_chirp_live_discovery_filters_maps_sorts_and_caches() {
        let voices_payload = json!({
            "voices": [
                // Non-Chirp3-HD entries must be ignored
                {
                    "languageCodes": ["en-GB"],
                    "name": "en-GB-Neural2-A",
                    "ssmlGender": "FEMALE",
                    "naturalSampleRateHertz": 24000
                },
                {
                    "languageCodes": ["en-US"],
                    "name": "en-US-Chirp-HD-D",
                    "ssmlGender": "MALE",
                    "naturalSampleRateHertz": 24000
                },
                // Out-of-scope locale for default filter
                {
                    "languageCodes": ["de-DE"],
                    "name": "de-DE-Chirp3-HD-Achernar",
                    "ssmlGender": "FEMALE",
                    "naturalSampleRateHertz": 24000
                },
                {
                    "languageCodes": ["en-IN"],
                    "name": "en-IN-Chirp3-HD-Kore",
                    "ssmlGender": "FEMALE",
                    "naturalSampleRateHertz": 24000
                },
                {
                    "languageCodes": ["nl-BE"],
                    "name": "nl-BE-Chirp3-HD-Orus",
                    "ssmlGender": "MALE",
                    "naturalSampleRateHertz": 24000
                },
                // Deliberately unsorted matching entries across NL, US, AU, UK
                {
                    "languageCodes": ["nl-NL"],
                    "name": "nl-NL-Chirp3-HD-Sulafat",
                    "ssmlGender": "FEMALE",
                    "naturalSampleRateHertz": 24000
                },
                {
                    "languageCodes": ["en-US"],
                    "name": "en-US-Chirp3-HD-Zubenelgenubi",
                    "ssmlGender": "MALE",
                    "naturalSampleRateHertz": 24000
                },
                {
                    "languageCodes": ["en-AU"],
                    "name": "en-AU-Chirp3-HD-Polaris",
                    "ssmlGender": "SSML_VOICE_GENDER_UNSPECIFIED",
                    "naturalSampleRateHertz": 24000
                },
                {
                    "languageCodes": ["en-GB"],
                    "name": "en-GB-Chirp3-HD-Zephyr",
                    "ssmlGender": "FEMALE",
                    "naturalSampleRateHertz": 24000
                },
                {
                    "languageCodes": ["en-GB"],
                    "name": "en-GB-Chirp3-HD-Achernar",
                    "ssmlGender": "FEMALE",
                    "naturalSampleRateHertz": 24000
                },
                // Duplicate entry must be deduplicated cleanly
                {
                    "languageCodes": ["en-GB"],
                    "name": "en-GB-Chirp3-HD-Achernar",
                    "ssmlGender": "FEMALE",
                    "naturalSampleRateHertz": 24000
                }
            ]
        });

        let (base_url, hits, captured_headers) =
            spawn_mock_voices_server(StatusCode::OK, voices_payload).await;

        // 1. Default GOOGLE_TTS_LOCALES ("en-GB,en-AU,en-US,nl-NL")
        let provider = GoogleChirpProvider::new(
            &base_url,
            GoogleTtsAuth::ApiKey("live-api-key".to_string()),
            Some("quota-proj-1".to_string()),
            GOOGLE_TTS_DEFAULT_VOICE,
            GOOGLE_TTS_DEFAULT_LANGUAGE_CODE,
        );

        let first = provider.fetch_catalog().await.expect("live catalog");
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Verify auth headers matched synthesize()
        let hdrs = captured_headers
            .lock()
            .unwrap()
            .take()
            .expect("headers captured");
        assert_eq!(hdrs.api_key.as_deref(), Some("live-api-key"));
        assert_eq!(hdrs.quota_project.as_deref(), Some("quota-proj-1"));
        assert!(hdrs.authorization.is_none());

        // Verify exact sort order (UK A-Z, AU, US, NL) and exclusions
        let ids: Vec<&str> = first.voices.iter().map(|v| v.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "en-GB-Chirp3-HD-Achernar",
                "en-GB-Chirp3-HD-Zephyr",
                "en-AU-Chirp3-HD-Polaris",
                "en-US-Chirp3-HD-Zubenelgenubi",
                "nl-NL-Chirp3-HD-Sulafat",
            ]
        );

        // Verify label, description, accent, and ssmlGender mapping
        assert_eq!(first.voices[0].label, "Achernar (UK · Chirp 3 HD)");
        assert_eq!(
            first.voices[0].description,
            "Chirp 3 HD · Soft, calm British female voice"
        );
        assert_eq!(first.voices[0].gender, "female");

        assert_eq!(first.voices[2].label, "Polaris (AU · Chirp 3 HD)");
        assert_eq!(first.voices[2].gender, "neutral");
        assert!(first.voices[2].description.starts_with("Chirp 3 HD · "));

        assert_eq!(first.voices[3].gender, "male");
        assert_eq!(first.voices[4].label, "Sulafat (NL · Chirp 3 HD)");
        assert_eq!(first.voices[4].accent, "NL");

        // Second fetch_catalog() MUST serve from in-memory cache without hitting upstream again
        let second = provider.fetch_catalog().await.expect("cached catalog");
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "second fetch_catalog() must hit in-memory cache, not upstream"
        );
        assert_eq!(second.voices.len(), first.voices.len());

        // 2. Custom GOOGLE_TTS_LOCALES ("nl-BE,de-DE") with Bearer auth
        let custom_provider = GoogleChirpProvider::new(
            &base_url,
            GoogleTtsAuth::AccessToken("ya29.bearer-token".to_string()),
            None,
            GOOGLE_TTS_DEFAULT_VOICE,
            GOOGLE_TTS_DEFAULT_LANGUAGE_CODE,
        )
        .with_locales("nl-be, de-de");

        let custom = custom_provider.fetch_catalog().await.expect("custom catalog");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        let hdrs2 = captured_headers
            .lock()
            .unwrap()
            .take()
            .expect("bearer headers captured");
        assert_eq!(
            hdrs2.authorization.as_deref(),
            Some("Bearer ya29.bearer-token")
        );
        assert!(hdrs2.api_key.is_none());

        let custom_ids: Vec<&str> = custom.voices.iter().map(|v| v.id.as_str()).collect();
        // NL (rank 3) comes before DE (rank 4)
        assert_eq!(
            custom_ids,
            vec!["nl-BE-Chirp3-HD-Orus", "de-DE-Chirp3-HD-Achernar"]
        );
        assert_eq!(custom.voices[0].accent, "NL");
        assert_eq!(custom.voices[0].label, "Orus (NL · Chirp 3 HD)");
        assert_eq!(custom.voices[1].accent, "DE");
        assert_eq!(custom.voices[1].label, "Achernar (DE · Chirp 3 HD)");

        // 3. Wildcard "*" / "all" includes every Chirp 3: HD locale (UK, AU, US, NL, then DE, IN)
        let all_provider = GoogleChirpProvider::new(
            &base_url,
            GoogleTtsAuth::ApiKey("k".to_string()),
            None,
            GOOGLE_TTS_DEFAULT_VOICE,
            GOOGLE_TTS_DEFAULT_LANGUAGE_CODE,
        )
        .with_locales("*");

        let all_cat = all_provider.fetch_catalog().await.expect("wildcard catalog");
        let all_ids: Vec<&str> = all_cat.voices.iter().map(|v| v.id.as_str()).collect();
        assert_eq!(
            all_ids,
            vec![
                "en-GB-Chirp3-HD-Achernar",
                "en-GB-Chirp3-HD-Zephyr",
                "en-AU-Chirp3-HD-Polaris",
                "en-US-Chirp3-HD-Zubenelgenubi",
                "nl-BE-Chirp3-HD-Orus",
                "nl-NL-Chirp3-HD-Sulafat",
                "de-DE-Chirp3-HD-Achernar",
                "en-IN-Chirp3-HD-Kore",
            ]
        );
        assert_eq!(
            all_cat
                .voices
                .iter()
                .find(|v| v.id == "en-IN-Chirp3-HD-Kore")
                .unwrap()
                .accent,
            "IN"
        );
    }

    #[tokio::test]
    async fn google_chirp_fallback_respects_custom_locales_and_recovers_on_next_call() {
        // Custom locales fallback produces 30 speakers per requested locale
        let (base_url, hits, _) = spawn_mock_voices_server(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "error": "transient" }),
        )
        .await;

        let provider = GoogleChirpProvider::new(
            base_url,
            GoogleTtsAuth::ApiKey("k".to_string()),
            None,
            GOOGLE_TTS_DEFAULT_VOICE,
            GOOGLE_TTS_DEFAULT_LANGUAGE_CODE,
        )
        .with_locales("en-GB,nl-NL");

        let fallback1 = provider.fetch_catalog().await.expect("fallback catalog");
        assert_eq!(fallback1.voices.len(), 60);
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Failed fetches must NOT be cached so recovery succeeds once upstream is healthy
        let fallback2 = provider.fetch_catalog().await.expect("fallback catalog 2");
        assert_eq!(fallback2.voices.len(), 60);
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn google_chirp_owns_voice_and_env_lookup() {
        let provider = GoogleChirpProvider::new(
            GOOGLE_TTS_DEFAULT_BASE_URL,
            GoogleTtsAuth::ApiKey("test-key".to_string()),
            None,
            GOOGLE_TTS_DEFAULT_VOICE,
            GOOGLE_TTS_DEFAULT_LANGUAGE_CODE,
        );

        assert!(provider.owns_voice("en-GB-Chirp3-HD-Charon"));
        assert!(provider.owns_voice("nl-NL-Chirp3-HD-Kore"));
        assert!(provider.owns_voice("  en-gb-chirp3-hd-leda  "));
        assert!(provider.owns_voice("cmn-Hans-CN-Chirp3-HD-Puck"));
        assert!(!provider.owns_voice("uk_london_male"));
        assert!(!provider.owns_voice("af_heart"));
        assert!(!provider.owns_voice(""));
        assert_eq!(
            provider.model_preview_namespace_for_voice("en-GB-Chirp3-HD-Charon", "qwen3-tts-0.6b"),
            None
        );

        assert!(GoogleChirpProvider::from_env_lookup(|_| None).is_none());
        let with_key = GoogleChirpProvider::from_env_lookup(|k| match k {
            "GOOGLE_TTS_API_KEY" => Some("k-123".to_string()),
            "GOOGLE_TTS_LOCALES" => Some("en-GB, en-IN".to_string()),
            _ => None,
        })
        .expect("provider from API key");
        assert_eq!(
            with_key.locales,
            GoogleLocaleFilter::Locales(vec!["en-GB".to_string(), "en-IN".to_string()])
        );

        let with_all = GoogleChirpProvider::from_env_lookup(|k| match k {
            "GOOGLE_TTS_ACCESS_TOKEN" => Some("tok-123".to_string()),
            "GOOGLE_TTS_LOCALES" => Some("all".to_string()),
            _ => None,
        })
        .expect("provider from access token");
        assert_eq!(with_all.locales, GoogleLocaleFilter::All);

        assert_eq!(google_locale_to_accent("en-GB"), "UK");
        assert_eq!(google_locale_to_accent("en-AU"), "AU");
        assert_eq!(google_locale_to_accent("en-US"), "US");
        assert_eq!(google_locale_to_accent("en-IN"), "IN");
        assert_eq!(google_locale_to_accent("nl-NL"), "NL");
        assert_eq!(google_locale_to_accent("nl-BE"), "NL");
        assert_eq!(google_locale_to_accent("cmn-Hans-CN"), "CN");
        assert_eq!(google_locale_to_accent("fr-FR"), "FR");
    }

    #[tokio::test]
    async fn google_chirp_synthesize_with_api_key_decodes_base64_and_sends_headers() {
        let raw_opus = b"OggS\x00\x02fake-opus-payload".to_vec();
        let encoded = base64::engine::general_purpose::STANDARD.encode(&raw_opus);
        let (base_url, captured) =
            spawn_mock_google_server(StatusCode::OK, json!({ "audioContent": encoded })).await;

        let provider = GoogleChirpProvider::new(
            base_url,
            GoogleTtsAuth::ApiKey("gcp-api-key-123".to_string()),
            Some("my-quota-project".to_string()),
            GOOGLE_TTS_DEFAULT_VOICE,
            GOOGLE_TTS_DEFAULT_LANGUAGE_CODE,
        );

        let audio = provider
            .synthesize(
                "Goedemorgen, alles staat klaar.",
                "nl-NL-Chirp3-HD-Kore",
                "nl",
                SynthesizeOptions::default(),
            )
            .await
            .expect("synthesis should succeed");

        assert_eq!(audio.bytes, raw_opus);
        assert_eq!(audio.content_type, "audio/ogg;codecs=opus");
        assert!(audio.duration_ms >= 500);

        let req = captured.lock().unwrap().take().expect("request captured");
        assert_eq!(req.api_key.as_deref(), Some("gcp-api-key-123"));
        assert_eq!(req.quota_project.as_deref(), Some("my-quota-project"));
        assert!(req.authorization.is_none());

        let body = req.body.expect("json body");
        assert_eq!(body["input"]["text"], "Goedemorgen, alles staat klaar.");
        assert_eq!(body["voice"]["languageCode"], "nl-NL");
        assert_eq!(body["voice"]["name"], "nl-NL-Chirp3-HD-Kore");
        assert_eq!(body["audioConfig"]["audioEncoding"], "OGG_OPUS");
        assert!(body["audioConfig"].get("speakingRate").is_none());
    }

    #[tokio::test]
    async fn google_chirp_synthesize_with_access_token_speed_and_kokoro_fallback() {
        let raw_opus = b"OggS\x00\x02fast-opus".to_vec();
        let encoded = base64::engine::general_purpose::STANDARD.encode(&raw_opus);
        let (base_url, captured) =
            spawn_mock_google_server(StatusCode::OK, json!({ "audioContent": encoded })).await;

        let provider = GoogleChirpProvider::new(
            base_url,
            GoogleTtsAuth::AccessToken("ya29.mock-token".to_string()),
            None,
            "en-GB-Chirp3-HD-Charon",
            "en-US",
        );

        // Kokoro voice IDs (e.g. default TTS_INTRO_VOICE="bf_emma") fall back to default_voice.
        let audio = provider
            .synthesize(
                "Build passed.",
                "bf_emma",
                "en",
                SynthesizeOptions {
                    speed: 1.25,
                    pause_preset: None,
                },
            )
            .await
            .expect("synthesis should succeed");

        assert_eq!(audio.bytes, raw_opus);

        let req = captured.lock().unwrap().take().expect("request captured");
        assert_eq!(req.authorization.as_deref(), Some("Bearer ya29.mock-token"));
        assert!(req.api_key.is_none());
        assert!(req.quota_project.is_none());

        let body = req.body.expect("json body");
        assert_eq!(body["voice"]["languageCode"], "en-GB");
        assert_eq!(body["voice"]["name"], "en-GB-Chirp3-HD-Charon");
        assert_eq!(body["audioConfig"]["audioEncoding"], "OGG_OPUS");
        assert_eq!(body["audioConfig"]["speakingRate"], json!(1.25));
    }

    #[tokio::test]
    async fn google_chirp_propagates_upstream_errors() {
        let (base_url, _) = spawn_mock_google_server(
            StatusCode::FORBIDDEN,
            json!({ "error": { "message": "Text-to-Speech API has not been used in project" } }),
        )
        .await;

        let provider = GoogleChirpProvider::new(
            base_url,
            GoogleTtsAuth::ApiKey("bad-key".to_string()),
            None,
            GOOGLE_TTS_DEFAULT_VOICE,
            GOOGLE_TTS_DEFAULT_LANGUAGE_CODE,
        );

        let err = provider
            .synthesize(
                "Hello",
                "en-AU-Chirp3-HD-Orus",
                "en",
                SynthesizeOptions::default(),
            )
            .await
            .expect_err("expected upstream error");
        match err {
            TtsError::Upstream { status, body } => {
                assert_eq!(status, 403);
                assert!(body.contains("Text-to-Speech API"));
            }
            other => panic!("expected TtsError::Upstream, got {other:?}"),
        }
    }

    #[test]
    fn google_chirp_ssml_explicit_speak_passthrough_verbatim() {
        let raw = "<speak>Hello <break time=\"500ms\"/> <sub alias=\"sequel lite\">SQLite</sub> &amp; friends!</speak>";
        assert_eq!(
            build_google_chirp_input(raw, Some("studio")),
            GoogleSynthesisInput::Ssml {
                ssml: raw.to_string()
            }
        );

        let with_attrs = "  <speak xml:lang=\"en-GB\">Ready.<break time=\"300ms\"/> Go!</speak>\n";
        assert_eq!(
            build_google_chirp_input(with_attrs, None),
            GoogleSynthesisInput::Ssml {
                ssml: "<speak xml:lang=\"en-GB\">Ready.<break time=\"300ms\"/> Go!</speak>"
                    .to_string()
            }
        );

        // `<speaker>` must NOT be confused with `<speak>`
        let not_speak = "<speaker>Alice</speak>";
        assert_eq!(
            build_google_chirp_input(not_speak, Some("off")),
            GoogleSynthesisInput::Text {
                text: not_speak.to_string()
            }
        );
    }

    #[test]
    fn google_chirp_ssml_plain_text_without_terms_or_pauses_stays_input_text() {
        let plain = "R&D checks <all> passed cleanly.";
        assert_eq!(
            build_google_chirp_input(plain, None),
            GoogleSynthesisInput::Text {
                text: plain.to_string()
            }
        );
        assert_eq!(
            build_google_chirp_input(plain, Some("off")),
            GoogleSynthesisInput::Text {
                text: plain.to_string()
            }
        );
        // Single sentence with no internal boundary stays plain text even under studio
        assert_eq!(
            build_google_chirp_input("Staging checks passed cleanly.", Some("studio")),
            GoogleSynthesisInput::Text {
                text: "Staging checks passed cleanly.".to_string()
            }
        );
    }

    #[test]
    fn google_chirp_ssml_dev_jargon_aliases_and_xml_escaping() {
        let input = "SQLite & KWin <evdev> on ROCm + GGUF: \"ready\" & 'tested'";
        let built = build_google_chirp_input(input, Some("off"));
        assert_eq!(
            built,
            GoogleSynthesisInput::Ssml {
                ssml: concat!(
                    "<speak>",
                    "<sub alias=\"sequel lite\">SQLite</sub> &amp; ",
                    "<sub alias=\"K win\">KWin</sub> &lt;<sub alias=\"ev dev\">evdev</sub>&gt; ",
                    "on <sub alias=\"rock em\">ROCm</sub> + ",
                    "<sub alias=\"G G U F\">GGUF</sub>: ",
                    "&quot;ready&quot; &amp; &apos;tested&apos;",
                    "</speak>"
                )
                .to_string()
            }
        );

        // Case-insensitive matching + whole-word protection (no partial/identifier hits)
        let boundary_input = "sqlite3 my_evdev_hook kwindow Tauri nginx kubectl ffmpeg ONNX";
        assert_eq!(
            build_google_chirp_input(boundary_input, None),
            GoogleSynthesisInput::Ssml {
                ssml: concat!(
                    "<speak>sqlite3 my_evdev_hook kwindow ",
                    "<sub alias=\"tow-ree\">Tauri</sub> ",
                    "<sub alias=\"engine X\">nginx</sub> ",
                    "<sub alias=\"kube control\">kubectl</sub> ",
                    "<sub alias=\"F F em peg\">ffmpeg</sub> ",
                    "<sub alias=\"on-ix\">ONNX</sub></speak>"
                )
                .to_string()
            }
        );
    }

    #[test]
    fn google_chirp_ssml_pause_presets_protect_versions_ellipses_urls_and_abbrevs() {
        let text = "Upgraded to v0.2.8 on 1.7B! Note: check server.py and https://example.com:8080/api; wait... e.g. Dr. Smith said \"done.\" Next step?";
        let studio = build_google_chirp_input(text, Some("studio"));
        assert_eq!(
            studio,
            GoogleSynthesisInput::Ssml {
                ssml: concat!(
                    "<speak>",
                    "Upgraded to v0.2.8 on 1.7B!<break time=\"420ms\"/> ",
                    "Note:<break time=\"260ms\"/> check server.py and https://example.com:8080/api;<break time=\"260ms\"/> ",
                    "wait... e.g. Dr. Smith said &quot;done.&quot;<break time=\"420ms\"/> ",
                    "Next step?",
                    "</speak>"
                )
                .to_string()
            }
        );

        let brisk = build_google_chirp_input("First: a; b. Second!", Some("brisk"));
        assert_eq!(
            brisk,
            GoogleSynthesisInput::Ssml {
                ssml: "<speak>First:<break time=\"140ms\"/> a;<break time=\"140ms\"/> b.<break time=\"220ms\"/> Second!</speak>".to_string()
            }
        );

        let balanced = build_google_chirp_input("First: a. Second!", Some("balanced"));
        assert_eq!(
            balanced,
            GoogleSynthesisInput::Ssml {
                ssml: "<speak>First:<break time=\"200ms\"/> a.<break time=\"320ms\"/> Second!</speak>".to_string()
            }
        );
    }

    #[tokio::test]
    async fn google_chirp_synthesize_sends_ssml_payload_and_widened_speaking_rate() {
        let raw_opus = b"OggS\x00\x02ssml-opus".to_vec();
        let encoded = base64::engine::general_purpose::STANDARD.encode(&raw_opus);
        let (base_url, captured) =
            spawn_mock_google_server(StatusCode::OK, json!({ "audioContent": encoded })).await;

        let provider = GoogleChirpProvider::new(
            base_url,
            GoogleTtsAuth::ApiKey("gcp-ssml-key".to_string()),
            None,
            GOOGLE_TTS_DEFAULT_VOICE,
            GOOGLE_TTS_DEFAULT_LANGUAGE_CODE,
        );
        assert!(provider.supports_pause_preset());
        assert!(provider.supports_pause_preset_for_voice("en-GB-Chirp3-HD-Charon"));

        // 1. Auto-SSML via dev terms + studio pause preset + speakingRate > 2.0 (2.5 allowed up to 4.0)
        provider
            .synthesize(
                "Note: SQLite v0.2.8 is ready. Check KWin & evdev!",
                "en-GB-Chirp3-HD-Charon",
                "en",
                SynthesizeOptions {
                    speed: 2.5,
                    pause_preset: Some("studio"),
                },
            )
            .await
            .expect("auto-SSML synthesis should succeed");

        let req1 = captured.lock().unwrap().take().expect("request 1 captured");
        let body1 = req1.body.expect("json body 1");
        assert!(body1["input"].get("text").is_none());
        assert_eq!(
            body1["input"]["ssml"],
            "<speak>Note:<break time=\"260ms\"/> <sub alias=\"sequel lite\">SQLite</sub> v0.2.8 is ready.<break time=\"420ms\"/> Check <sub alias=\"K win\">KWin</sub> &amp; <sub alias=\"ev dev\">evdev</sub>!</speak>"
        );
        assert!(body1.get("customPronunciations").is_none());
        assert_eq!(body1["audioConfig"]["speakingRate"], json!(2.5));

        // 2. Explicit <speak>...</speak> pass-through + clamp upper bound 5.0 -> 4.0
        let explicit = "<speak>Custom <break time=\"600ms\"/> pause.</speak>";
        provider
            .synthesize(
                explicit,
                "en-GB-Chirp3-HD-Charon",
                "en",
                SynthesizeOptions {
                    speed: 5.0,
                    pause_preset: Some("studio"),
                },
            )
            .await
            .expect("explicit SSML synthesis should succeed");

        let req2 = captured.lock().unwrap().take().expect("request 2 captured");
        let body2 = req2.body.expect("json body 2");
        assert!(body2["input"].get("text").is_none());
        assert_eq!(body2["input"]["ssml"], explicit);
        assert_eq!(body2["audioConfig"]["speakingRate"], json!(4.0));
    }

    #[tokio::test]
    async fn openai_compat_fetch_catalog_uses_in_memory_cache_and_invalidates_on_model_switch() {
        use axum::routing::{get, post};

        let hits = Arc::new(AtomicUsize::new(0));
        let active_model = Arc::new(std::sync::Mutex::new("model-a".to_string()));

        let hits_voices = Arc::clone(&hits);
        let model_voices = Arc::clone(&active_model);
        let model_switch = Arc::clone(&active_model);

        let app = Router::new()
            .route(
                "/v1/audio/voices",
                get(move || {
                    let hits = Arc::clone(&hits_voices);
                    let model = Arc::clone(&model_voices);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        let cur = model.lock().unwrap().clone();
                        Json(json!({
                            "active_model": cur,
                            "voices": [{ "id": "nova_warm", "label": "Nova Warm" }],
                            "models": [
                                { "id": "model-a", "label": "Model A" },
                                { "id": "model-b", "label": "Model B" }
                            ]
                        }))
                    }
                }),
            )
            .route(
                "/v1/audio/model",
                post(move |Json(body): Json<serde_json::Value>| {
                    let model = Arc::clone(&model_switch);
                    async move {
                        let next = body["model_id"].as_str().unwrap_or("model-b").to_string();
                        *model.lock().unwrap() = next.clone();
                        Json(json!({ "active_model": next }))
                    }
                }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let provider = OpenAiCompatProvider::new(
            format!("http://{addr}"),
            None,
            "model-a",
            Some("nova_warm".to_string()),
        );

        let first = provider.fetch_catalog().await.expect("first catalog");
        assert_eq!(first.active_model.as_deref(), Some("model-a"));
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Second call within 60s TTL serves from in-memory cache without another HTTP hit.
        let second = provider.fetch_catalog().await.expect("cached catalog");
        assert_eq!(second.active_model.as_deref(), Some("model-a"));
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "second fetch_catalog() must hit in-memory cache"
        );

        // Switching active model invalidates the catalog cache immediately.
        let switched = provider.set_active_model("model-b").await.expect("switch");
        assert_eq!(switched, "model-b");
        let after_switch = provider.fetch_catalog().await.expect("refreshed catalog");
        assert_eq!(after_switch.active_model.as_deref(), Some("model-b"));
        assert_eq!(
            hits.load(Ordering::SeqCst),
            2,
            "set_active_model() must invalidate catalog cache"
        );
    }

    #[tokio::test]
    async fn openai_compat_fetch_catalog_parses_optional_style_hint_and_trims_blank_values() {
        use axum::routing::get;

        let app = Router::new().route(
            "/v1/audio/voices",
            get(|| async {
                Json(json!({
                    "active_model": "qwen3-tts-0.6b",
                    "voices": [
                        {
                            "id": "pirate_narrator",
                            "label": "Pirate Narrator",
                            "description": "Swashbuckling theatrical narrator",
                            "accent": "British",
                            "gender": "Male",
                            "style_hint": "  Speak like a friendly sea captain; open with 'Ahoy!' while keeping technical updates concise.  "
                        },
                        {
                            "id": "blank_hint_voice",
                            "label": "Blank Hint",
                            "style_hint": "   "
                        },
                        {
                            "id": "plain_voice",
                            "label": "Plain Voice",
                            "description": "Neutral voice"
                        }
                    ]
                }))
            }),
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let provider = OpenAiCompatProvider::new(
            format!("http://{addr}"),
            None,
            "qwen3-tts-0.6b",
            None,
        );

        let catalog = provider.fetch_catalog().await.expect("catalog expected");
        assert_eq!(catalog.voices.len(), 3);

        assert_eq!(catalog.voices[0].id, "pirate_narrator");
        assert_eq!(
            catalog.voices[0].style_hint.as_deref(),
            Some("Speak like a friendly sea captain; open with 'Ahoy!' while keeping technical updates concise.")
        );

        assert_eq!(catalog.voices[1].id, "blank_hint_voice");
        assert_eq!(catalog.voices[1].style_hint, None);

        assert_eq!(catalog.voices[2].id, "plain_voice");
        assert_eq!(catalog.voices[2].style_hint, None);
    }
}
