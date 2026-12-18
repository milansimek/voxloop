pub mod cloud;
pub mod kokoro;
pub mod loudness;

pub use loudness::{
    LoudnessNormalization, TARGET_SPEECH_LUFS, apply_k_weighting, measure_integrated_lufs,
    normalize_encoded_audio_to_ogg_opus, normalize_speech_loudness,
};

use crate::config::{ServerConfig, TtsProviderKind};
use async_trait::async_trait;
use sha2::{Digest, Sha256};
use std::process::Stdio;
use std::sync::Arc;
use thiserror::Error;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use voxloop_core::{TtsModelInfo, VoicePreset};

#[derive(Debug, Clone, Default)]
pub struct TtsBackendCatalog {
    pub voices: Vec<VoicePreset>,
    pub active_model: Option<String>,
    pub models: Vec<TtsModelInfo>,
}

#[derive(Debug, Clone)]
pub struct SynthesizedAudio {
    pub bytes: Vec<u8>,
    pub content_type: String,
    pub duration_ms: u64,
}

#[derive(Debug, Error)]
pub enum TtsError {
    #[error("TTS model not ready: {0}")]
    ModelMissing(String),
    #[error("TTS configuration error: {0}")]
    Config(String),
    #[error("TTS inference error: {0}")]
    Inference(String),
    #[error("TTS HTTP error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("TTS upstream returned HTTP {status}: {body}")]
    Upstream { status: u16, body: String },
    #[error("audio encoding failed: {0}")]
    Encode(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SynthesizeOptions<'a> {
    pub speed: f32,
    pub pause_preset: Option<&'a str>,
}

impl Default for SynthesizeOptions<'_> {
    fn default() -> Self {
        Self {
            speed: 1.0,
            pause_preset: None,
        }
    }
}

#[async_trait]
pub trait TtsProvider: Send + Sync {
    fn name(&self) -> &'static str;

    fn display_name(&self) -> String {
        self.name().to_string()
    }

    async fn synthesize(
        &self,
        text: &str,
        voice_id: &str,
        lang: &str,
        options: SynthesizeOptions<'_>,
    ) -> Result<SynthesizedAudio, TtsError>;

    async fn fetch_catalog(&self) -> Option<TtsBackendCatalog> {
        None
    }

    /// Returns `true` when this provider explicitly owns `voice_id`
    /// (used by `CompositeTtsProvider` to route voices to the secondary backend).
    fn owns_voice(&self, _voice_id: &str) -> bool {
        false
    }

    /// Whether this provider (or its primary backend) supports sentence `pause_preset`.
    fn supports_pause_preset(&self) -> bool {
        false
    }

    /// Whether the backend handling `voice_id` supports sentence `pause_preset`.
    fn supports_pause_preset_for_voice(&self, _voice_id: &str) -> bool {
        self.supports_pause_preset()
    }

    fn cache_namespace(&self) -> String {
        self.name().to_string()
    }

    /// Cache namespace for a specific voice (composite providers delegate to the
    /// backend that will synthesize `voice_id`).
    fn cache_namespace_for_voice(&self, _voice_id: &str) -> String {
        self.cache_namespace()
    }

    /// Cache namespace when a preview explicitly requests `model_id` for `voice_id`.
    /// Returns `None` when the backend for `voice_id` does not use multi-model
    /// preview namespaces (so callers fall back to `cache_namespace_for_voice`).
    fn model_preview_namespace_for_voice(
        &self,
        _voice_id: &str,
        model_id: &str,
    ) -> Option<String> {
        Some(format!("{}:{model_id}", self.name()))
    }

    async fn set_active_model(&self, _model_id: &str) -> Result<String, TtsError> {
        Err(TtsError::Config(
            "model switching is not supported by this TTS provider".to_string(),
        ))
    }
}

/// Routes TTS requests across a primary provider (e.g. local Qwen3-TTS or Kokoro)
/// and a secondary provider (e.g. Google Cloud Chirp 3: HD) based on `owns_voice`.
pub struct CompositeTtsProvider {
    primary: Arc<dyn TtsProvider>,
    secondary: Arc<dyn TtsProvider>,
    display_name: String,
}

impl CompositeTtsProvider {
    pub fn new(primary: Arc<dyn TtsProvider>, secondary: Arc<dyn TtsProvider>) -> Self {
        let display_name = format!("{}+{}", primary.display_name(), secondary.display_name());
        Self {
            primary,
            secondary,
            display_name,
        }
    }

    fn backend_for_voice(&self, voice_id: &str) -> &dyn TtsProvider {
        if self.secondary.owns_voice(voice_id) {
            self.secondary.as_ref()
        } else {
            self.primary.as_ref()
        }
    }
}

#[async_trait]
impl TtsProvider for CompositeTtsProvider {
    fn name(&self) -> &'static str {
        "composite"
    }

    fn display_name(&self) -> String {
        self.display_name.clone()
    }

    fn owns_voice(&self, voice_id: &str) -> bool {
        self.secondary.owns_voice(voice_id) || self.primary.owns_voice(voice_id)
    }

    fn supports_pause_preset(&self) -> bool {
        self.primary.supports_pause_preset() || self.secondary.supports_pause_preset()
    }

    fn supports_pause_preset_for_voice(&self, voice_id: &str) -> bool {
        self.backend_for_voice(voice_id)
            .supports_pause_preset_for_voice(voice_id)
    }

    fn cache_namespace(&self) -> String {
        self.primary.cache_namespace()
    }

    fn cache_namespace_for_voice(&self, voice_id: &str) -> String {
        self.backend_for_voice(voice_id)
            .cache_namespace_for_voice(voice_id)
    }

    fn model_preview_namespace_for_voice(
        &self,
        voice_id: &str,
        model_id: &str,
    ) -> Option<String> {
        self.backend_for_voice(voice_id)
            .model_preview_namespace_for_voice(voice_id, model_id)
    }

    async fn fetch_catalog(&self) -> Option<TtsBackendCatalog> {
        let (primary_catalog, secondary_catalog) =
            tokio::join!(self.primary.fetch_catalog(), self.secondary.fetch_catalog());

        if primary_catalog.is_none() {
            tracing::warn!(
                primary = self.primary.name(),
                secondary = self.secondary.name(),
                "primary TTS catalog unavailable; returning secondary voices only"
            );
        }
        if secondary_catalog.is_none() {
            tracing::warn!(
                primary = self.primary.name(),
                secondary = self.secondary.name(),
                "secondary TTS catalog unavailable; returning primary voices only"
            );
        }

        if primary_catalog.is_none() && secondary_catalog.is_none() {
            return None;
        }

        let mut voices = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut active_model = None;
        let mut models = Vec::new();

        if let Some(primary) = primary_catalog {
            active_model = primary.active_model;
            models = primary.models;
            for voice in primary.voices {
                if seen.insert(voice.id.clone()) {
                    voices.push(voice);
                }
            }
        }

        if let Some(secondary) = secondary_catalog {
            for voice in secondary.voices {
                if seen.insert(voice.id.clone()) {
                    voices.push(voice);
                }
            }
        }

        Some(TtsBackendCatalog {
            voices,
            active_model,
            models,
        })
    }

    async fn set_active_model(&self, model_id: &str) -> Result<String, TtsError> {
        self.primary.set_active_model(model_id).await
    }

    async fn synthesize(
        &self,
        text: &str,
        voice_id: &str,
        lang: &str,
        options: SynthesizeOptions<'_>,
    ) -> Result<SynthesizedAudio, TtsError> {
        self.backend_for_voice(voice_id)
            .synthesize(text, voice_id, lang, options)
            .await
    }
}

pub fn speed_cache_key_suffix(speed: f32) -> String {
    if !speed.is_finite() || (speed - 1.0).abs() < 0.005 {
        String::new()
    } else {
        format!("@s{speed:.2}")
    }
}

pub fn pause_preset_cache_key_suffix(preset: &str) -> String {
    let trimmed = preset.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed == "off" {
        String::new()
    } else {
        format!("@p{trimmed}")
    }
}

/// Built-in metadata for the 8 English Kokoro-82M voices shipped by default.
pub fn default_kokoro_presets() -> Vec<VoicePreset> {
    vec![
        VoicePreset {
            id: "af_heart".to_string(),
            label: "Heart".to_string(),
            description: "Warm, expressive American female voice".to_string(),
            accent: "American".to_string(),
            gender: "Female".to_string(),
            tempo: None,
            style_hint: None,
        },
        VoicePreset {
            id: "af_bella".to_string(),
            label: "Bella".to_string(),
            description: "Clear, friendly American female voice".to_string(),
            accent: "American".to_string(),
            gender: "Female".to_string(),
            tempo: None,
            style_hint: None,
        },
        VoicePreset {
            id: "bf_emma".to_string(),
            label: "Emma".to_string(),
            description: "Crisp, composed British female voice".to_string(),
            accent: "British".to_string(),
            gender: "Female".to_string(),
            tempo: None,
            style_hint: None,
        },
        VoicePreset {
            id: "bf_isabella".to_string(),
            label: "Isabella".to_string(),
            description: "Smooth, articulate British female voice".to_string(),
            accent: "British".to_string(),
            gender: "Female".to_string(),
            tempo: None,
            style_hint: None,
        },
        VoicePreset {
            id: "am_adam".to_string(),
            label: "Adam".to_string(),
            description: "Steady, grounded American male voice".to_string(),
            accent: "American".to_string(),
            gender: "Male".to_string(),
            tempo: None,
            style_hint: None,
        },
        VoicePreset {
            id: "am_michael".to_string(),
            label: "Michael".to_string(),
            description: "Natural, conversational American male voice".to_string(),
            accent: "American".to_string(),
            gender: "Male".to_string(),
            tempo: None,
            style_hint: None,
        },
        VoicePreset {
            id: "bm_george".to_string(),
            label: "George".to_string(),
            description: "Rich, authoritative British male voice".to_string(),
            accent: "British".to_string(),
            gender: "Male".to_string(),
            tempo: None,
            style_hint: None,
        },
        VoicePreset {
            id: "bm_lewis".to_string(),
            label: "Lewis".to_string(),
            description: "Calm, clear British male voice".to_string(),
            accent: "British".to_string(),
            gender: "Male".to_string(),
            tempo: None,
            style_hint: None,
        },
    ]
}

pub fn build_tts_provider(config: &ServerConfig) -> Result<Option<Arc<dyn TtsProvider>>, TtsError> {
    let primary: Arc<dyn TtsProvider> = match config.tts_provider {
        TtsProviderKind::None => return Ok(None),
        TtsProviderKind::GoogleChirp => {
            return Ok(Some(Arc::new(cloud::GoogleChirpProvider::from_env()?)));
        }
        TtsProviderKind::LocalKokoro => {
            Arc::new(kokoro::LocalKokoroProvider::new(config.kokoro_dir()))
        }
        TtsProviderKind::FishAudio => Arc::new(cloud::FishAudioProvider::from_env()?),
        TtsProviderKind::Deepgram => Arc::new(cloud::DeepgramProvider::from_env()?),
        TtsProviderKind::OpenaiCompat => Arc::new(cloud::OpenAiCompatProvider::from_env()?),
        TtsProviderKind::Elevenlabs => Arc::new(cloud::ElevenLabsProvider::from_env()?),
    };

    Ok(Some(attach_google_chirp_if_present(
        primary,
        cloud::GoogleChirpProvider::from_env_if_configured(),
    )))
}

fn attach_google_chirp_if_present(
    primary: Arc<dyn TtsProvider>,
    google_chirp: Option<cloud::GoogleChirpProvider>,
) -> Arc<dyn TtsProvider> {
    if let Some(google) = google_chirp {
        tracing::info!(
            primary = primary.name(),
            secondary = google.name(),
            "auto-attached Google Cloud Chirp 3: HD alongside primary TTS provider"
        );
        Arc::new(CompositeTtsProvider::new(primary, Arc::new(google)))
    } else {
        primary
    }
}

pub fn tts_cache_hash(provider: &str, voice_id: &str, lang: &str, text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(provider.as_bytes());
    hasher.update(b"\0");
    hasher.update(voice_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(lang.as_bytes());
    hasher.update(b"\0");
    hasher.update(text.as_bytes());
    hasher.update(b"\0loudnorm-v2");
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

pub async fn pcm_f32_to_ogg_opus(pcm: &[f32], sample_rate: u32) -> Result<Vec<u8>, TtsError> {
    let mut raw = Vec::with_capacity(pcm.len() * 4);
    for &sample in pcm {
        let clamped = sample.clamp(-1.0, 1.0);
        raw.extend_from_slice(&clamped.to_le_bytes());
    }

    let mut child = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "f32le",
            "-ar",
            &sample_rate.to_string(),
            "-ac",
            "1",
            "-i",
            "pipe:0",
            "-c:a",
            "libopus",
            "-b:a",
            "48k",
            "-vbr",
            "on",
            "-f",
            "ogg",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| TtsError::Encode(format!("failed to spawn ffmpeg: {e}")))?;

    let writer = child.stdin.take().map(|mut stdin| {
        tokio::spawn(async move {
            let res = stdin.write_all(&raw).await;
            let _ = stdin.shutdown().await;
            res
        })
    });

    let output = child
        .wait_with_output()
        .await
        .map_err(|e| TtsError::Encode(format!("ffmpeg wait error: {e}")))?;

    if let Some(handle) = writer {
        let _ = handle.await;
    }

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(TtsError::Encode(format!(
            "ffmpeg exited with {}: {}",
            output.status,
            stderr.trim()
        )));
    }

    Ok(output.stdout)
}

pub fn estimate_duration_ms_from_text(text: &str) -> u64 {
    let words = text.split_whitespace().count().max(1) as u64;
    // ~150 wpm => 400 ms per word
    (words * 400).max(500)
}

/// Derive a concise, natural spoken sender label (1–4 words) for the prepended announcer intro
/// ("New message from <short session name>.").
pub fn spoken_sender_name(
    project: &str,
    session_title: Option<&str>,
    agent_peer: &str,
) -> Option<String> {
    fn is_generic_name(raw: &str) -> bool {
        let lower = raw.trim().to_ascii_lowercase();
        lower.is_empty()
            || matches!(
                lower.as_str(),
                "home" | "workspace" | "config" | "tmp" | "temp" | "src" | "root" | "default" | "user" | "users"
            )
    }

    fn clean_phrase(raw: &str, max_words: usize) -> Option<String> {
        // Cut at common title separators so long titles stay brief
        let head = raw
            .split([':', '|', '—', '–', '(', '['])
            .next()
            .unwrap_or(raw);
        let words: Vec<String> = head
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .take(max_words)
            .map(|w| {
                let mut chars = w.chars();
                match chars.next() {
                    Some(first) => {
                        let rest: String = chars.collect();
                        if w.len() <= 3 && w.chars().all(|c| c.is_ascii_uppercase()) {
                            w.to_string()
                        } else {
                            format!("{}{}", first.to_uppercase(), rest.to_lowercase())
                        }
                    }
                    None => String::new(),
                }
            })
            .collect();
        if words.is_empty() {
            None
        } else {
            Some(words.join(" "))
        }
    }

    // 1. Prefer a concise session title prefix (e.g. "Main Antigravity (workstation)" -> "Main Antigravity")
    if let Some(title) = session_title {
        if !is_generic_name(title) {
            if let Some(name) = clean_phrase(title, 3) {
                if !is_generic_name(&name) {
                    return Some(name);
                }
            }
        }
    }

    // 2. Fall back to a specific project name (e.g. "voxloop" -> "Voxloop")
    if !is_generic_name(project) {
        if let Some(name) = clean_phrase(project, 4) {
            return Some(name);
        }
    }

    // 3. Fall back to agent peer with harness prefix and 4-hex session suffix stripped
    let mut parts: Vec<&str> = agent_peer
        .trim()
        .split(['-', '_'])
        .filter(|p| !p.is_empty())
        .collect();
    if let Some(first) = parts.first() {
        if matches!(
            first.to_ascii_lowercase().as_str(),
            "agy" | "claude" | "opencode" | "hermes" | "agent"
        ) && parts.len() > 1
        {
            parts.remove(0);
        }
    }
    if let Some(last) = parts.last() {
        if last.len() == 4 && last.chars().all(|c| c.is_ascii_hexdigit()) && parts.len() > 1 {
            parts.pop();
        }
    }
    let joined = parts.join(" ");
    if is_generic_name(&joined) {
        None
    } else {
        clean_phrase(&joined, 3)
    }
}

/// Prepend `lead_in_ms` of silence to an encoded audio clip and re-encode to Ogg/Opus via `ffmpeg`.
pub async fn prepend_silence_to_audio(
    body_bytes: &[u8],
    lead_in_ms: u32,
) -> Result<Vec<u8>, TtsError> {
    if lead_in_ms == 0 {
        return Ok(body_bytes.to_vec());
    }

    let dir = tempfile::Builder::new()
        .prefix("voxloop-leadin-")
        .tempdir()
        .map_err(|e| TtsError::Encode(format!("failed creating temp dir: {e}")))?;
    let body_path = dir.path().join("body.audio");

    tokio::fs::write(&body_path, body_bytes)
        .await
        .map_err(|e| TtsError::Encode(format!("failed writing body clip: {e}")))?;

    let lead_in_sec = format!("{:.3}", (lead_in_ms as f64 / 1000.0).max(0.001));
    let filter = format!(
        "aevalsrc=0:s=48000:c=mono:d={lead_in_sec}[lead];\
         [0:a]aresample=48000,aformat=channel_layouts=mono[a0];\
         [lead][a0]concat=n=2:v=0:a=1[out]"
    );

    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(&body_path)
        .args([
            "-filter_complex",
            &filter,
            "-map",
            "[out]",
            "-c:a",
            "libopus",
            "-b:a",
            "48k",
            "-vbr",
            "on",
            "-f",
            "ogg",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| TtsError::Encode(format!("failed to run ffmpeg lead-in: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(TtsError::Encode(format!(
            "ffmpeg lead-in exited with {}: {}",
            output.status,
            stderr.trim()
        )));
    }

    if output.stdout.is_empty() {
        return Err(TtsError::Encode(
            "ffmpeg lead-in produced empty output".to_string(),
        ));
    }

    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_short_spoken_sender_name() {
        assert_eq!(
            spoken_sender_name(
                "infra-cluster",
                Some("Main Antigravity (workstation)"),
                "agy-infra-cluster-55e5"
            ),
            Some("Main Antigravity".to_string())
        );
        assert_eq!(
            spoken_sender_name(
                "voxloop",
                Some("VoxLoop: Architecture & Interactive Mockups"),
                "agy-voxloop-c658"
            ),
            Some("Voxloop".to_string())
        );
        assert_eq!(
            spoken_sender_name("voxloop", None, "agy-voxloop-c658"),
            Some("Voxloop".to_string())
        );
        assert_eq!(
            spoken_sender_name("home", None, "agy-mobile-designer-fcc3"),
            Some("Mobile Designer".to_string())
        );
    }

    #[test]
    fn speed_cache_key_suffix_preserves_default_and_formats_overrides() {
        assert_eq!(speed_cache_key_suffix(1.0), "");
        assert_eq!(speed_cache_key_suffix(1.004), "");
        assert_eq!(speed_cache_key_suffix(0.996), "");
        assert_eq!(speed_cache_key_suffix(1.2), "@s1.20");
        assert_eq!(speed_cache_key_suffix(0.85), "@s0.85");
    }

    #[test]
    fn pause_preset_cache_key_suffix_and_hash_differ_across_presets() {
        assert_eq!(pause_preset_cache_key_suffix("off"), "");
        assert_eq!(pause_preset_cache_key_suffix("brisk"), "@pbrisk");
        assert_eq!(pause_preset_cache_key_suffix("balanced"), "@pbalanced");
        assert_eq!(pause_preset_cache_key_suffix("studio"), "@pstudio");

        let presets = ["off", "brisk", "balanced", "studio"];
        let hashes: Vec<String> = presets
            .iter()
            .map(|p| {
                let voice_key = format!("nova_warm{}", pause_preset_cache_key_suffix(p));
                tts_cache_hash("openai_compat:model-a", &voice_key, "en", "First. Second.")
            })
            .collect();
        let unique: std::collections::HashSet<&String> = hashes.iter().collect();
        assert_eq!(
            unique.len(),
            presets.len(),
            "all pause presets must yield distinct cache hashes: {hashes:?}"
        );
    }

    #[test]
    fn attach_google_chirp_wraps_primary_only_when_configured() {
        let primary: Arc<dyn TtsProvider> =
            Arc::new(kokoro::LocalKokoroProvider::new(std::path::PathBuf::from("/tmp/kokoro")));

        let unwrapped = attach_google_chirp_if_present(Arc::clone(&primary), None);
        assert_eq!(unwrapped.name(), "local_kokoro");
        assert_eq!(unwrapped.display_name(), "local_kokoro");

        let google = cloud::GoogleChirpProvider::new(
            "http://127.0.0.1:1",
            cloud::GoogleTtsAuth::ApiKey("k".to_string()),
            None,
            "en-GB-Chirp3-HD-Charon",
            "en-US",
        );
        let wrapped = attach_google_chirp_if_present(primary, Some(google));
        assert_eq!(wrapped.name(), "composite");
        assert_eq!(wrapped.display_name(), "local_kokoro+google_chirp");
        assert_eq!(wrapped.cache_namespace_for_voice("af_heart"), "local_kokoro");
        assert_eq!(
            wrapped.cache_namespace_for_voice("en-GB-Chirp3-HD-Charon"),
            "google_chirp:chirp3-hd"
        );
    }

    #[test]
    fn composite_isolates_namespaces_and_capabilities_between_qwen_and_chirp() {
        let qwen: Arc<dyn TtsProvider> = Arc::new(cloud::OpenAiCompatProvider::new(
            "http://127.0.0.1:1",
            None,
            "qwen3-tts-0.6b",
            Some("uk_london_male".to_string()),
        ));
        let chirp: Arc<dyn TtsProvider> = Arc::new(cloud::GoogleChirpProvider::new(
            "http://127.0.0.1:2",
            cloud::GoogleTtsAuth::ApiKey("k".to_string()),
            None,
            "en-GB-Chirp3-HD-Charon",
            "en-US",
        ));
        let composite = CompositeTtsProvider::new(qwen, chirp);

        assert_eq!(composite.display_name(), "openai_compat+google_chirp");
        assert!(composite.supports_pause_preset());
        assert!(composite.supports_pause_preset_for_voice("uk_london_male"));
        assert!(composite.supports_pause_preset_for_voice("en-GB-Chirp3-HD-Charon"));

        assert_eq!(
            composite.cache_namespace_for_voice("uk_london_male"),
            "openai_compat:qwen3-tts-0.6b"
        );
        assert_eq!(
            composite.cache_namespace_for_voice("en-GB-Chirp3-HD-Charon"),
            "google_chirp:chirp3-hd"
        );
        assert_eq!(
            composite.model_preview_namespace_for_voice("uk_london_male", "qwen3-tts-1.7b"),
            Some("openai_compat:qwen3-tts-1.7b".to_string())
        );
        assert_eq!(
            composite.model_preview_namespace_for_voice("en-GB-Chirp3-HD-Charon", "qwen3-tts-1.7b"),
            None
        );
    }
}
