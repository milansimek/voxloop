use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use thiserror::Error;

pub const DEFAULT_SERVER_URL: &str = "http://127.0.0.1:8787";
pub const ENV_SERVER_URL: &str = "VOXLOOP_SERVER";
pub const ENV_TOKEN: &str = "VOXLOOP_TOKEN";

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("could not determine config directory (HOME / XDG_CONFIG_HOME not set)")]
    NoConfigDir,
    #[error("could not determine data directory (HOME / XDG_DATA_HOME not set)")]
    NoDataDir,
    #[error("failed to read config file {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to parse config file {path}: {source}")]
    Parse {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("failed to write config file {path}: {source}")]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{0}")]
    Invalid(String),
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfigSource {
    Flag,
    Env,
    File,
    Default,
    Unset,
}

impl ConfigSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Flag => "flag",
            Self::Env => "env",
            Self::File => "config",
            Self::Default => "default",
            Self::Unset => "unset",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedConfig {
    pub server_url: String,
    pub server_url_source: ConfigSource,
    pub token: Option<String>,
    pub token_source: ConfigSource,
    pub config_path: Option<PathBuf>,
}

/// Returns `~/.config/voxloop/config.json` (or `$XDG_CONFIG_HOME/voxloop/config.json`).
pub fn default_config_path() -> Result<PathBuf, ConfigError> {
    if let Some(xdg) = non_empty_env("XDG_CONFIG_HOME") {
        return Ok(PathBuf::from(xdg).join("voxloop").join("config.json"));
    }
    if let Some(home) = non_empty_env("HOME") {
        return Ok(PathBuf::from(home)
            .join(".config")
            .join("voxloop")
            .join("config.json"));
    }
    #[cfg(windows)]
    if let Some(appdata) = non_empty_env("APPDATA") {
        return Ok(PathBuf::from(appdata).join("voxloop").join("config.json"));
    }
    Err(ConfigError::NoConfigDir)
}

/// Returns `$XDG_DATA_HOME/voxloop/attachments` or `~/.local/share/voxloop/attachments`.
pub fn default_attachments_dir() -> Result<PathBuf, ConfigError> {
    if let Some(xdg) = non_empty_env("XDG_DATA_HOME") {
        return Ok(PathBuf::from(xdg).join("voxloop").join("attachments"));
    }
    if let Some(home) = non_empty_env("HOME") {
        return Ok(PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("voxloop")
            .join("attachments"));
    }
    #[cfg(windows)]
    if let Some(local_appdata) = non_empty_env("LOCALAPPDATA") {
        return Ok(PathBuf::from(local_appdata)
            .join("voxloop")
            .join("attachments"));
    }
    Err(ConfigError::NoDataDir)
}

pub fn normalize_server_url(raw: &str) -> Result<String, ConfigError> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(ConfigError::Invalid("server URL must not be empty".to_string()));
    }
    if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        return Err(ConfigError::Invalid(format!(
            "server URL must start with http:// or https:// (got '{trimmed}')"
        )));
    }
    Ok(trimmed.to_string())
}

pub fn load_file_config(path: &Path) -> Result<FileConfig, ConfigError> {
    if !path.exists() {
        return Ok(FileConfig::default());
    }
    let content = fs::read_to_string(path).map_err(|source| ConfigError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    if content.trim().is_empty() {
        return Ok(FileConfig::default());
    }
    serde_json::from_str(&content).map_err(|source| ConfigError::Parse {
        path: path.to_path_buf(),
        source,
    })
}

pub fn save_file_config(path: &Path, cfg: &FileConfig) -> Result<(), ConfigError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| ConfigError::Write {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    let json = serde_json::to_string_pretty(cfg)
        .map_err(|e| ConfigError::Invalid(format!("failed to serialize config: {e}")))?;
    let payload = format!("{json}\n");

    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .map_err(|source| ConfigError::Write {
                path: path.to_path_buf(),
                source,
            })?;
        file.write_all(payload.as_bytes())
            .map_err(|source| ConfigError::Write {
                path: path.to_path_buf(),
                source,
            })?;
        file.flush().map_err(|source| ConfigError::Write {
            path: path.to_path_buf(),
            source,
        })?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|source| {
            ConfigError::Write {
                path: path.to_path_buf(),
                source,
            }
        })?;
    }

    #[cfg(not(unix))]
    {
        let mut file = fs::File::create(path).map_err(|source| ConfigError::Write {
            path: path.to_path_buf(),
            source,
        })?;
        file.write_all(payload.as_bytes())
            .map_err(|source| ConfigError::Write {
                path: path.to_path_buf(),
                source,
            })?;
        file.flush().map_err(|source| ConfigError::Write {
            path: path.to_path_buf(),
            source,
        })?;
    }

    Ok(())
}

pub fn resolve_config(
    flag_server: Option<&str>,
    flag_token: Option<&str>,
) -> Result<ResolvedConfig, ConfigError> {
    let config_path = default_config_path().ok();
    let file_cfg = match &config_path {
        Some(path) => load_file_config(path)?,
        None => FileConfig::default(),
    };
    let env_server = non_empty_env(ENV_SERVER_URL);
    let env_token = non_empty_env(ENV_TOKEN);

    resolve_config_from_parts(
        flag_server,
        env_server.as_deref(),
        flag_token,
        env_token.as_deref(),
        &file_cfg,
        config_path,
    )
}

pub fn resolve_config_from_parts(
    flag_server: Option<&str>,
    env_server: Option<&str>,
    flag_token: Option<&str>,
    env_token: Option<&str>,
    file_cfg: &FileConfig,
    config_path: Option<PathBuf>,
) -> Result<ResolvedConfig, ConfigError> {
    let (raw_server, server_url_source) = if let Some(s) = clean_opt(flag_server) {
        (s, ConfigSource::Flag)
    } else if let Some(s) = clean_opt(env_server) {
        (s, ConfigSource::Env)
    } else if let Some(s) = clean_opt(file_cfg.server_url.as_deref()) {
        (s, ConfigSource::File)
    } else {
        (DEFAULT_SERVER_URL.to_string(), ConfigSource::Default)
    };

    let server_url = normalize_server_url(&raw_server)?;

    let (token, token_source) = if let Some(t) = clean_opt(flag_token) {
        (Some(t), ConfigSource::Flag)
    } else if let Some(t) = clean_opt(env_token) {
        (Some(t), ConfigSource::Env)
    } else if let Some(t) = clean_opt(file_cfg.token.as_deref()) {
        (Some(t), ConfigSource::File)
    } else {
        (None, ConfigSource::Unset)
    };

    Ok(ResolvedConfig {
        server_url,
        server_url_source,
        token,
        token_source,
        config_path,
    })
}

pub fn mask_token(token: &str) -> String {
    let chars: Vec<char> = token.chars().collect();
    if chars.len() <= 8 {
        return "****".to_string();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 2..].iter().collect();
    format!("{head}…{tail}")
}

fn clean_opt(val: Option<&str>) -> Option<String> {
    val.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub(crate) fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolution_priority_matches_spec() {
        let file = FileConfig {
            server_url: Some("https://file.example.ts.net/".to_string()),
            token: Some("file-tok".to_string()),
        };

        // Flag beats env and file.
        let r1 = resolve_config_from_parts(
            Some("https://flag.example.ts.net/"),
            Some("https://env.example.ts.net"),
            Some("flag-tok"),
            Some("env-tok"),
            &file,
            None,
        )
        .unwrap();
        assert_eq!(r1.server_url, "https://flag.example.ts.net");
        assert_eq!(r1.server_url_source, ConfigSource::Flag);
        assert_eq!(r1.token.as_deref(), Some("flag-tok"));
        assert_eq!(r1.token_source, ConfigSource::Flag);

        // Env beats file.
        let r2 = resolve_config_from_parts(
            None,
            Some("https://env.example.ts.net/"),
            None,
            Some("env-tok"),
            &file,
            None,
        )
        .unwrap();
        assert_eq!(r2.server_url, "https://env.example.ts.net");
        assert_eq!(r2.server_url_source, ConfigSource::Env);
        assert_eq!(r2.token.as_deref(), Some("env-tok"));
        assert_eq!(r2.token_source, ConfigSource::Env);

        // File beats default.
        let r3 = resolve_config_from_parts(None, None, None, None, &file, None).unwrap();
        assert_eq!(r3.server_url, "https://file.example.ts.net");
        assert_eq!(r3.server_url_source, ConfigSource::File);
        assert_eq!(r3.token.as_deref(), Some("file-tok"));
        assert_eq!(r3.token_source, ConfigSource::File);

        // Default when nothing is set.
        let r4 = resolve_config_from_parts(
            None,
            None,
            None,
            None,
            &FileConfig::default(),
            None,
        )
        .unwrap();
        assert_eq!(r4.server_url, DEFAULT_SERVER_URL);
        assert_eq!(r4.server_url_source, ConfigSource::Default);
        assert_eq!(r4.token, None);
        assert_eq!(r4.token_source, ConfigSource::Unset);
    }

    #[test]
    fn save_and_load_config_sets_0600_on_unix() {
        let dir = std::env::temp_dir().join(format!(
            "voxloop-config-test-{}",
            std::process::id()
        ));
        let path = dir.join("voxloop").join("config.json");
        let cfg = FileConfig {
            server_url: Some("https://voice.example.ts.net".to_string()),
            token: Some("tok-1234567890".to_string()),
        };

        save_file_config(&path, &cfg).unwrap();
        let loaded = load_file_config(&path).unwrap();
        assert_eq!(loaded, cfg);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
