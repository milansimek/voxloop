use clap::{Args, Parser, Subcommand, ValueEnum};
use std::net::SocketAddr;
use std::path::PathBuf;
use voxloop_core::DEFAULT_PREVIEW_SECS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "snake_case")]
pub enum TtsProviderKind {
    LocalKokoro,
    FishAudio,
    Deepgram,
    OpenaiCompat,
    Elevenlabs,
    GoogleChirp,
    None,
}

impl TtsProviderKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::LocalKokoro => "local_kokoro",
            Self::FishAudio => "fish_audio",
            Self::Deepgram => "deepgram",
            Self::OpenaiCompat => "openai_compat",
            Self::Elevenlabs => "elevenlabs",
            Self::GoogleChirp => "google_chirp",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "lowercase")]
pub enum ModelTarget {
    All,
    Kokoro,
    Parakeet,
    Speaker,
}

#[derive(Debug, Parser)]
#[command(
    name = "voxloop-server",
    version,
    about = "Central VoxLoop server (HTTP/SSE + SQLite WAL + Kokoro TTS + Parakeet STT + Web Push)"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    #[command(flatten)]
    pub serve: ServeArgs,
}

#[derive(Debug, Subcommand)]
#[allow(clippy::large_enum_variant)]
pub enum Command {
    /// Start the HTTP + SSE server (default when no subcommand is given)
    Serve(ServeArgs),
    /// Download local ONNX models (Kokoro-82M Q8 TTS and/or Parakeet TDT 0.6B v3 STT)
    DownloadModels(DownloadModelsArgs),
}

#[derive(Debug, Clone, Args)]
pub struct ServeArgs {
    /// Bind address for the HTTP server
    #[arg(long, env = "VOXLOOP_BIND", default_value = "127.0.0.1:8787")]
    pub bind: SocketAddr,

    /// Persistent data directory for SQLite DB, audio cache, and ONNX models
    #[arg(long, env = "VOXLOOP_DATA_DIR")]
    pub data_dir: Option<PathBuf>,

    /// Optional directory containing the built static PWA (e.g. web/dist)
    #[arg(long, env = "VOXLOOP_WEB_DIR")]
    pub web_dir: Option<PathBuf>,

    /// Optional directory containing bundled static voice preview clips (<bucket>/<voice_id>.opus)
    #[arg(long, env = "VOXLOOP_VOICE_PREVIEWS_DIR")]
    pub voice_previews_dir: Option<PathBuf>,

    /// Optional Bearer write token protecting agent CLI endpoints (POST /messages)
    #[arg(long, env = "VOXLOOP_TOKEN")]
    pub token: Option<String>,

    /// TTS synthesis backend
    #[arg(
        long,
        env = "TTS_PROVIDER",
        value_enum,
        default_value_t = TtsProviderKind::LocalKokoro
    )]
    pub tts_provider: TtsProviderKind,

    /// Optional default TTS voice overriding deterministic per-peer voice selection
    #[arg(long, env = "TTS_DEFAULT_VOICE")]
    pub default_voice: Option<String>,

    /// Optional announcer voice for prepending "New message from <session>." (set to "none" to disable)
    #[arg(long, env = "TTS_INTRO_VOICE", default_value = "bf_emma")]
    pub intro_voice: String,

    /// Silent lead-in milliseconds prepended to spoken messages to wake Bluetooth audio links (0 disables)
    #[arg(long, env = "TTS_LEAD_IN_MS", default_value_t = 0)]
    pub lead_in_ms: u32,

    /// Default auto-send preview countdown seconds after STT completes
    #[arg(
        long,
        env = "VOXLOOP_DEFAULT_PREVIEW_SECS",
        default_value_t = DEFAULT_PREVIEW_SECS
    )]
    pub default_preview_secs: u32,

    /// VAPID contact subject for Web Push JWTs (mailto: or https:// URI)
    #[arg(
        long,
        env = "VOXLOOP_VAPID_SUBJECT",
        default_value = "mailto:voxloop@example.com"
    )]
    pub vapid_subject: String,

    /// Optional OpenAI-compatible chat completions base URL for Stage-2 dispatch routing
    #[arg(long, env = "DISPATCH_LLM_URL")]
    pub dispatch_llm_url: Option<String>,

    /// Optional model name for Stage-2 dispatch LLM routing
    #[arg(long, env = "DISPATCH_LLM_MODEL")]
    pub dispatch_llm_model: Option<String>,

    /// Optional Bearer API key for Stage-2 dispatch LLM routing
    #[arg(long, env = "DISPATCH_LLM_API_KEY")]
    pub dispatch_llm_api_key: Option<String>,

    /// Timeout in milliseconds for Stage-2 dispatch LLM routing calls
    #[arg(long, env = "DISPATCH_LLM_TIMEOUT_MS", default_value_t = 1500)]
    pub dispatch_llm_timeout_ms: u64,

    /// Optional OpenAI-compatible STT base URL (e.g. http://127.0.0.1:8790 or https://api.openai.com/v1)
    #[arg(long, env = "STT_BASE_URL")]
    pub stt_base_url: Option<String>,

    /// Optional Bearer API key for remote OpenAI-compatible STT endpoints
    #[arg(long, env = "STT_API_KEY")]
    pub stt_api_key: Option<String>,

    /// Model identifier sent to the remote OpenAI-compatible STT endpoint
    #[arg(long, env = "STT_MODEL", default_value = "whisper-large-v3-turbo")]
    pub stt_model: String,

    /// Request timeout in seconds for remote OpenAI-compatible STT calls before falling back to local Parakeet
    #[arg(long, env = "STT_TIMEOUT_SECS", default_value_t = 15)]
    pub stt_timeout_secs: u64,
}

#[derive(Debug, Clone, Args)]
pub struct DownloadModelsArgs {
    /// Which model bundle(s) to download
    #[arg(long, value_enum, default_value_t = ModelTarget::All)]
    pub models: ModelTarget,

    /// Persistent data directory where models/<name> will be stored
    #[arg(long, env = "VOXLOOP_DATA_DIR")]
    pub data_dir: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub bind: SocketAddr,
    pub data_dir: PathBuf,
    pub web_dir: Option<PathBuf>,
    pub voice_previews_dir: Option<PathBuf>,
    pub token: Option<String>,
    pub tts_provider: TtsProviderKind,
    pub default_voice: Option<String>,
    pub intro_voice: Option<String>,
    pub lead_in_ms: u32,
    pub default_preview_secs: u32,
    pub vapid_subject: String,
    pub dispatch_llm_url: Option<String>,
    pub dispatch_llm_model: Option<String>,
    pub dispatch_llm_api_key: Option<String>,
    pub dispatch_llm_timeout_ms: u64,
    pub stt_base_url: Option<String>,
    pub stt_api_key: Option<String>,
    pub stt_model: String,
    pub stt_timeout_secs: u64,
}

impl ServerConfig {
    pub fn from_serve_args(args: ServeArgs) -> Self {
        let data_dir = resolve_data_dir(args.data_dir);
        let web_dir = args.web_dir.or_else(|| {
            let candidate = PathBuf::from("web/dist");
            if candidate.is_dir() {
                Some(candidate)
            } else {
                None
            }
        });
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf));
        let voice_previews_dir = resolve_voice_previews_dir(
            args.voice_previews_dir,
            web_dir.as_deref(),
            exe_dir.as_deref(),
            &data_dir,
        );
        let token = args.token.and_then(|t| {
            let trimmed = t.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        });

        let default_voice = args.default_voice.and_then(|v| {
            let trimmed = v.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        });

        let intro_voice = {
            let trimmed = args.intro_voice.trim();
            if trimmed.is_empty()
                || trimmed.eq_ignore_ascii_case("none")
                || trimmed.eq_ignore_ascii_case("off")
                || trimmed.eq_ignore_ascii_case("false")
            {
                None
            } else {
                Some(trimmed.to_string())
            }
        };

        let trim_non_empty = |opt: Option<String>| -> Option<String> {
            opt.and_then(|v| {
                let trimmed = v.trim().to_string();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                }
            })
        };

        let dispatch_llm_url = trim_non_empty(args.dispatch_llm_url);
        let dispatch_llm_model = trim_non_empty(args.dispatch_llm_model);
        let dispatch_llm_api_key = trim_non_empty(args.dispatch_llm_api_key);
        let dispatch_llm_timeout_ms = if args.dispatch_llm_timeout_ms == 0 {
            1500
        } else {
            args.dispatch_llm_timeout_ms
        };

        let stt_base_url = trim_non_empty(args.stt_base_url);
        let stt_api_key = trim_non_empty(args.stt_api_key);
        let stt_model = trim_non_empty(Some(args.stt_model))
            .unwrap_or_else(|| "whisper-large-v3-turbo".to_string());
        let stt_timeout_secs = if args.stt_timeout_secs == 0 {
            15
        } else {
            args.stt_timeout_secs
        };

        Self {
            bind: args.bind,
            data_dir,
            web_dir,
            voice_previews_dir,
            token,
            tts_provider: args.tts_provider,
            default_voice,
            intro_voice,
            lead_in_ms: args.lead_in_ms,
            default_preview_secs: args.default_preview_secs,
            vapid_subject: args.vapid_subject,
            dispatch_llm_url,
            dispatch_llm_model,
            dispatch_llm_api_key,
            dispatch_llm_timeout_ms,
            stt_base_url,
            stt_api_key,
            stt_model,
            stt_timeout_secs,
        }
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("voxloop.db")
    }

    pub fn audio_dir(&self) -> PathBuf {
        self.data_dir.join("audio")
    }

    pub fn attachments_dir(&self) -> PathBuf {
        self.data_dir.join("attachments")
    }

    pub fn models_dir(&self) -> PathBuf {
        self.data_dir.join("models")
    }

    pub fn kokoro_dir(&self) -> PathBuf {
        self.models_dir().join("kokoro")
    }

    pub fn parakeet_dir(&self) -> PathBuf {
        self.models_dir().join("parakeet-v3")
    }

    pub fn speaker_dir(&self) -> PathBuf {
        self.models_dir().join("speaker")
    }
}

pub fn resolve_data_dir(override_dir: Option<PathBuf>) -> PathBuf {
    if let Some(dir) = override_dir {
        return dir;
    }
    if let Some(base) = dirs::data_dir() {
        return base.join("voxloop");
    }
    PathBuf::from(".voxloop-data")
}

pub fn resolve_voice_previews_dir(
    override_dir: Option<PathBuf>,
    web_dir: Option<&std::path::Path>,
    exe_dir: Option<&std::path::Path>,
    data_dir: &std::path::Path,
) -> Option<PathBuf> {
    if let Some(dir) = override_dir.filter(|p| !p.as_os_str().is_empty()) {
        return Some(dir);
    }

    let mut candidates = Vec::new();
    if let Some(web) = web_dir {
        if let Some(parent) = web.parent() {
            candidates.push(parent.join("assets").join("voice-previews"));
            if let Some(grandparent) = parent.parent() {
                candidates.push(grandparent.join("assets").join("voice-previews"));
            }
        }
    }
    if let Some(exe) = exe_dir
        && let Some(parent) = exe.parent()
    {
        candidates.push(parent.join("assets").join("voice-previews"));
    }
    candidates.push(PathBuf::from("assets").join("voice-previews"));
    candidates.push(data_dir.join("voice-previews"));

    candidates.into_iter().find(|path| path.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_google_chirp_tts_provider_cli_flag() {
        let cli = Cli::try_parse_from(["voxloop-server", "--tts-provider", "google_chirp"])
            .expect("google_chirp should parse");
        assert_eq!(cli.serve.tts_provider, TtsProviderKind::GoogleChirp);
        assert_eq!(cli.serve.tts_provider.as_str(), "google_chirp");
    }

    #[test]
    fn lead_in_ms_defaults_to_zero_and_remains_configurable() {
        let default_cli = Cli::try_parse_from(["voxloop-server"]).expect("default args");
        assert_eq!(default_cli.serve.lead_in_ms, 0);

        let override_cli = Cli::try_parse_from(["voxloop-server", "--lead-in-ms", "500"])
            .expect("override args");
        assert_eq!(override_cli.serve.lead_in_ms, 500);
    }

    #[test]
    fn parses_remote_stt_cli_flags_and_normalizes_empty_values() {
        let default_cli = Cli::try_parse_from(["voxloop-server"]).expect("default args");
        let default_cfg = ServerConfig::from_serve_args(default_cli.serve);
        assert_eq!(default_cfg.stt_base_url, None);
        assert_eq!(default_cfg.stt_api_key, None);
        assert_eq!(default_cfg.stt_model, "whisper-large-v3-turbo");
        assert_eq!(default_cfg.stt_timeout_secs, 15);

        let custom_cli = Cli::try_parse_from([
            "voxloop-server",
            "--stt-base-url",
            "  http://127.0.0.1:8790/v1  ",
            "--stt-api-key",
            "  sk-demo-key  ",
            "--stt-model",
            "whisper-1",
            "--stt-timeout-secs",
            "25",
        ])
        .expect("custom STT args");
        let custom_cfg = ServerConfig::from_serve_args(custom_cli.serve);
        assert_eq!(
            custom_cfg.stt_base_url.as_deref(),
            Some("http://127.0.0.1:8790/v1")
        );
        assert_eq!(custom_cfg.stt_api_key.as_deref(), Some("sk-demo-key"));
        assert_eq!(custom_cfg.stt_model, "whisper-1");
        assert_eq!(custom_cfg.stt_timeout_secs, 25);

        let blank_cli = Cli::try_parse_from([
            "voxloop-server",
            "--stt-base-url",
            "   ",
            "--stt-api-key",
            "",
            "--stt-model",
            "   ",
            "--stt-timeout-secs",
            "0",
        ])
        .expect("blank STT args");
        let blank_cfg = ServerConfig::from_serve_args(blank_cli.serve);
        assert_eq!(blank_cfg.stt_base_url, None);
        assert_eq!(blank_cfg.stt_api_key, None);
        assert_eq!(blank_cfg.stt_model, "whisper-large-v3-turbo");
        assert_eq!(blank_cfg.stt_timeout_secs, 15);
    }

    #[test]
    fn resolves_voice_previews_dir_in_priority_order() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        let web_dist = root.join("repo").join("web").join("dist");
        let repo_previews = root.join("repo").join("assets").join("voice-previews");
        let data_dir = root.join("data");
        let data_previews = data_dir.join("voice-previews");
        std::fs::create_dir_all(&web_dist).unwrap();
        std::fs::create_dir_all(&repo_previews).unwrap();
        std::fs::create_dir_all(&data_previews).unwrap();

        // Explicit override wins even before checking other candidates
        let explicit = root.join("custom-previews");
        assert_eq!(
            resolve_voice_previews_dir(
                Some(explicit.clone()),
                Some(&web_dist),
                None,
                &data_dir
            ),
            Some(explicit)
        );

        // <web_dir>/../../assets/voice-previews (repo layout with web/dist) wins over data_dir
        assert_eq!(
            resolve_voice_previews_dir(None, Some(&web_dist), None, &data_dir),
            Some(repo_previews.clone())
        );

        // <web_dir>/../assets/voice-previews takes precedence when present
        let sibling_previews = root
            .join("repo")
            .join("web")
            .join("assets")
            .join("voice-previews");
        std::fs::create_dir_all(&sibling_previews).unwrap();
        assert_eq!(
            resolve_voice_previews_dir(None, Some(&web_dist), None, &data_dir),
            Some(sibling_previews)
        );

        // <exe_dir>/../assets/voice-previews resolves when web_dir is absent
        let exe_dir = root.join("install").join("bin");
        let exe_previews = root.join("install").join("assets").join("voice-previews");
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::create_dir_all(&exe_previews).unwrap();
        assert_eq!(
            resolve_voice_previews_dir(None, None, Some(&exe_dir), &data_dir),
            Some(exe_previews)
        );
    }
}
