use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use thiserror::Error;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::time::timeout;
use tracing::debug;
use voxloop_core::{HarnessKind, RoutableSession, SessionSource, new_dispatch_id};

const LIST_TIMEOUT: Duration = Duration::from_millis(1_500);
const SEND_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Error)]
pub enum AgentBusError {
    #[error("agent-bus binary is not installed on this host")]
    NotInstalled,
    #[error("timed out waiting for agent-bus send")]
    Timeout,
    #[error("failed executing agent-bus: {0}")]
    Io(#[from] std::io::Error),
    #[error("agent-bus send failed: {0}")]
    CommandFailed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentBusSendResult {
    pub id: String,
    pub recipient_listening: bool,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum AgentBusListPayload {
    Wrapped { peers: Vec<RawAgentBusPeer> },
    Array(Vec<RawAgentBusPeer>),
}

#[derive(Debug, Deserialize)]
struct RawAgentBusPeer {
    name: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    last_seen: Option<String>,
}

/// Locate `agent-bus` in `PATH` or `~/.local/bin/agent-bus`.
pub fn find_agent_bus_binary() -> Option<PathBuf> {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("agent-bus");
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }

    if let Some(home) = dirs::home_dir() {
        let candidate = home.join(".local/bin/agent-bus");
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }

    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Optionally list live peers from local `agent-bus` (`agent-bus list --json`, 1.5s timeout).
/// Silently returns an empty `Vec` if `agent-bus` is missing, times out, or errors.
pub async fn list_agent_bus_sessions() -> Vec<RoutableSession> {
    let Some(bin) = find_agent_bus_binary() else {
        return Vec::new();
    };

    let mut cmd = Command::new(&bin);
    cmd.args(["list", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let output = match timeout(LIST_TIMEOUT, cmd.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(err)) => {
            debug!(error = %err, "agent-bus list spawn failed; ignoring");
            return Vec::new();
        }
        Err(_) => {
            debug!("agent-bus list timed out after 1.5s; ignoring");
            return Vec::new();
        }
    };

    if !output.status.success() {
        debug!(status = %output.status, "agent-bus list returned non-zero status; ignoring");
        return Vec::new();
    }

    let host = local_hostname();
    match parse_agent_bus_list_json(&output.stdout, &host) {
        Ok(sessions) => sessions,
        Err(err) => {
            debug!(error = %err, "failed parsing agent-bus list JSON; ignoring");
            Vec::new()
        }
    }
}

/// Deliver a message to a local `agent-bus` peer via
/// `agent-bus send <peer> --from voxloop --stdin --json` (5s timeout).
pub async fn send_via_agent_bus(
    peer: &str,
    body: &str,
) -> Result<AgentBusSendResult, AgentBusError> {
    let Some(bin) = find_agent_bus_binary() else {
        return Err(AgentBusError::NotInstalled);
    };

    let mut child = Command::new(&bin)
        .args(["send", peer, "--from", "voxloop", "--stdin", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(body.as_bytes()).await?;
        stdin.shutdown().await?;
    }

    let output = timeout(SEND_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| AgentBusError::Timeout)??;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("exit status {}", output.status)
        };
        return Err(AgentBusError::CommandFailed(detail));
    }

    Ok(parse_agent_bus_send_json(&output.stdout))
}

pub fn parse_agent_bus_list_json(
    bytes: &[u8],
    host: &str,
) -> Result<Vec<RoutableSession>, serde_json::Error> {
    let payload: AgentBusListPayload = serde_json::from_slice(bytes)?;
    let peers = match payload {
        AgentBusListPayload::Wrapped { peers } => peers,
        AgentBusListPayload::Array(peers) => peers,
    };

    let now = Utc::now();
    let mut sessions = Vec::with_capacity(peers.len());
    for peer in peers {
        let name = peer.name.trim();
        if name.is_empty() {
            continue;
        }
        let harness = peer
            .kind
            .as_deref()
            .map(HarnessKind::from_db)
            .unwrap_or(HarnessKind::Other);
        let project = peer
            .cwd
            .as_deref()
            .and_then(|cwd| Path::new(cwd).file_name())
            .and_then(|s| s.to_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| name.to_string());
        let title = peer
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let listening = peer
            .status
            .as_deref()
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("listening"));
        let last_seen_at = peer
            .last_seen
            .as_deref()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or(now);

        sessions.push(RoutableSession {
            id: format!("agent-bus:{name}"),
            peer: name.to_string(),
            harness,
            host: host.to_string(),
            project,
            title,
            nickname: None,
            source: SessionSource::AgentBus,
            listening,
            last_seen_at,
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        });
    }

    Ok(sessions)
}

pub fn parse_agent_bus_send_json(bytes: &[u8]) -> AgentBusSendResult {
    let parsed: Option<Value> = serde_json::from_slice(bytes).ok();
    let id = parsed
        .as_ref()
        .and_then(|v| v.get("id").or_else(|| v.get("message_id")))
        .and_then(|v| {
            v.as_str()
                .map(str::to_string)
                .or_else(|| v.as_i64().map(|n| n.to_string()))
                .or_else(|| v.as_u64().map(|n| n.to_string()))
        })
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(new_dispatch_id);

    let recipient_listening = parsed
        .as_ref()
        .and_then(|v| {
            v.get("recipient_listening")
                .and_then(Value::as_bool)
                .or_else(|| v.get("listening").and_then(Value::as_bool))
                .or_else(|| {
                    v.get("status")
                        .and_then(Value::as_str)
                        .map(|s| s.eq_ignore_ascii_case("listening"))
                })
        })
        .unwrap_or(false);

    AgentBusSendResult {
        id,
        recipient_listening,
    }
}

fn trailing_hex4_suffix(peer: &str) -> Option<String> {
    let trimmed = peer.trim();
    let (prefix, suffix) = trimmed.rsplit_once('-')?;
    if !prefix.is_empty()
        && suffix.len() == 4
        && suffix.bytes().all(|b| b.is_ascii_hexdigit())
    {
        Some(suffix.to_ascii_lowercase())
    } else {
        None
    }
}

fn normalized_title(title: Option<&str>) -> Option<String> {
    title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
}

fn is_same_live_session(a: &RoutableSession, b: &RoutableSession) -> bool {
    if a.peer == b.peer {
        return true;
    }
    if a.harness != b.harness {
        return false;
    }
    if let (Some(ta), Some(tb)) = (
        normalized_title(a.title.as_deref()),
        normalized_title(b.title.as_deref()),
    ) && ta == tb
    {
        return true;
    }
    if let (Some(sa), Some(sb)) = (
        trailing_hex4_suffix(&a.peer),
        trailing_hex4_suffix(&b.peer),
    ) && sa == sb
    {
        return true;
    }
    false
}

fn merge_duplicate_sessions(a: RoutableSession, b: RoutableSession) -> RoutableSession {
    let a_is_primary = match (a.source, b.source) {
        (SessionSource::Voxloop, SessionSource::AgentBus) => a.listening || !b.listening,
        (SessionSource::AgentBus, SessionSource::Voxloop) => a.listening && !b.listening,
        _ => (a.listening, a.last_seen_at) >= (b.listening, b.last_seen_at),
    };

    let (mut primary, secondary) = if a_is_primary { (a, b) } else { (b, a) };

    primary.listening = primary.listening || secondary.listening;
    if secondary.last_seen_at > primary.last_seen_at {
        primary.last_seen_at = secondary.last_seen_at;
    }
    primary.last_interaction_at = match (primary.last_interaction_at, secondary.last_interaction_at)
    {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    let primary_project = primary.project.trim();
    let secondary_project = secondary.project.trim();
    if (primary_project.is_empty() || primary_project == primary.peer)
        && !secondary_project.is_empty()
        && secondary_project != secondary.peer
    {
        primary.project = secondary.project;
    }
    if normalized_title(primary.title.as_deref()).is_none()
        && normalized_title(secondary.title.as_deref()).is_some()
    {
        primary.title = secondary.title;
    }
    if normalized_title(primary.nickname.as_deref()).is_none()
        && normalized_title(secondary.nickname.as_deref()).is_some()
    {
        primary.nickname = secondary.nickname;
    }
    if primary.last_voice_id.is_none() {
        primary.last_voice_id = secondary.last_voice_id;
    }
    if primary.assigned_voice.is_none() {
        primary.assigned_voice = secondary.assigned_voice;
    }
    if primary.voice_label.is_none() {
        primary.voice_label = secondary.voice_label;
    }
    if primary.voice_style_hint.is_none() {
        primary.voice_style_hint = secondary.voice_style_hint;
    }

    primary
}

/// Merge standalone VoxLoop sessions with optional local `agent-bus` peers.
/// Deduplicates entries representing the same live session (exact peer, or same harness with
/// matching normalized non-empty title or trailing 4-hex suffix). Live `voxloop` listeners win
/// over `agent-bus`, while a live `agent-bus` listener wins over an idle/stale `voxloop` row;
/// metadata (`title`, `nickname`, `project`, `last_voice_id`, freshest `last_seen_at`, freshest `last_interaction_at`) is preserved.
pub fn merge_sessions(
    standalone: Vec<RoutableSession>,
    agent_bus: Vec<RoutableSession>,
) -> Vec<RoutableSession> {
    let mut merged: Vec<RoutableSession> = Vec::with_capacity(standalone.len() + agent_bus.len());

    for session in standalone.into_iter().chain(agent_bus) {
        if let Some(pos) = merged.iter().position(|existing| is_same_live_session(existing, &session))
        {
            let existing = merged.swap_remove(pos);
            merged.push(merge_duplicate_sessions(existing, session));
        } else {
            merged.push(session);
        }
    }

    merged.sort_by(|a, b| {
        b.listening
            .cmp(&a.listening)
            .then_with(|| b.last_seen_at.cmp(&a.last_seen_at))
            .then_with(|| a.peer.cmp(&b.peer))
    });
    merged
}

fn local_hostname() -> String {
    #[cfg(unix)]
    if let Ok(content) = std::fs::read_to_string("/etc/hostname") {
        let trimmed = content.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    std::env::var("HOSTNAME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "localhost".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_agent_bus_wrapped_peer_list() {
        let json = br#"{
            "peers": [
                {
                    "name": "claude-mobile-ui-12ab",
                    "kind": "claude",
                    "title": "Mobile UI polish",
                    "status": "listening",
                    "cwd": "/workspace/projects/mobile-ui",
                    "last_seen": "2026-05-01T12:00:00Z"
                },
                {
                    "name": "agy-ops-99ff",
                    "kind": "agy",
                    "title": "",
                    "status": "idle",
                    "cwd": "/workspace/ops-tools",
                    "last_seen": "2026-05-01T11:30:00Z"
                }
            ]
        }"#;

        let sessions = parse_agent_bus_list_json(json, "dev-box").unwrap();
        assert_eq!(sessions.len(), 2);

        assert_eq!(sessions[0].id, "agent-bus:claude-mobile-ui-12ab");
        assert_eq!(sessions[0].peer, "claude-mobile-ui-12ab");
        assert_eq!(sessions[0].harness, HarnessKind::Claude);
        assert_eq!(sessions[0].project, "mobile-ui");
        assert_eq!(sessions[0].title.as_deref(), Some("Mobile UI polish"));
        assert_eq!(sessions[0].source, SessionSource::AgentBus);
        assert!(sessions[0].listening);

        assert_eq!(sessions[1].peer, "agy-ops-99ff");
        assert_eq!(sessions[1].harness, HarnessKind::Agy);
        assert_eq!(sessions[1].project, "ops-tools");
        assert_eq!(sessions[1].title, None);
        assert!(!sessions[1].listening);
    }

    #[test]
    fn merge_sessions_prefers_standalone_voxloop_over_agent_bus() {
        let now = Utc::now();
        let standalone = vec![RoutableSession {
            id: "voxloop:agy-app-1111".to_string(),
            peer: "agy-app-1111".to_string(),
            harness: HarnessKind::Agy,
            host: "remote-box".to_string(),
            project: "app".to_string(),
            title: None,
            nickname: None,
            source: SessionSource::Voxloop,
            listening: true,
            last_seen_at: now,
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        }];
        let bus = vec![
            RoutableSession {
                id: "agent-bus:agy-app-1111".to_string(),
                peer: "agy-app-1111".to_string(),
                harness: HarnessKind::Agy,
                host: "local-box".to_string(),
                project: "app".to_string(),
                title: Some("App Session".to_string()),
                nickname: Some("Maya".to_string()),
                source: SessionSource::AgentBus,
                listening: false,
                last_seen_at: now,
                last_interaction_at: None,
                last_voice_id: None,
                assigned_voice: None,
                voice_label: None,
                voice_style_hint: None,
            },
            RoutableSession {
                id: "agent-bus:claude-docs-2222".to_string(),
                peer: "claude-docs-2222".to_string(),
                harness: HarnessKind::Claude,
                host: "local-box".to_string(),
                project: "docs".to_string(),
                title: Some("Docs".to_string()),
                nickname: None,
                source: SessionSource::AgentBus,
                listening: true,
                last_seen_at: now,
                last_interaction_at: None,
                last_voice_id: None,
                assigned_voice: None,
                voice_label: None,
                voice_style_hint: None,
            },
        ];

        let merged = merge_sessions(standalone, bus);
        assert_eq!(merged.len(), 2);

        let app = merged.iter().find(|s| s.peer == "agy-app-1111").unwrap();
        assert_eq!(app.source, SessionSource::Voxloop);
        assert_eq!(app.host, "remote-box");
        assert!(app.listening);
        assert_eq!(app.title.as_deref(), Some("App Session"));
        assert_eq!(app.nickname.as_deref(), Some("Maya"));

        let docs = merged.iter().find(|s| s.peer == "claude-docs-2222").unwrap();
        assert_eq!(docs.source, SessionSource::AgentBus);
    }

    #[test]
    fn merge_sessions_deduplicates_by_hex4_suffix_and_normalized_title() {
        let older = Utc::now() - chrono::Duration::minutes(5);
        let newer = Utc::now();

        let standalone = vec![
            RoutableSession {
                id: "voxloop:agy-voxloop-c658".to_string(),
                peer: "agy-voxloop-c658".to_string(),
                harness: HarnessKind::Agy,
                host: "dev-box".to_string(),
                project: "voxloop".to_string(),
                title: None,
                nickname: None,
                source: SessionSource::Voxloop,
                listening: false,
                last_seen_at: older,
                last_interaction_at: None,
                last_voice_id: None,
                assigned_voice: None,
                voice_label: None,
                voice_style_hint: None,
            },
            RoutableSession {
                id: "voxloop:claude-main-ws".to_string(),
                peer: "claude-main-ws".to_string(),
                harness: HarnessKind::Claude,
                host: "dev-box".to_string(),
                project: "workspace".to_string(),
                title: Some("Main Claude".to_string()),
                nickname: Some("Alex".to_string()),
                source: SessionSource::Voxloop,
                listening: true,
                last_seen_at: older,
                last_interaction_at: Some(newer),
                last_voice_id: Some("bm_george".to_string()),
                assigned_voice: None,
                voice_label: None,
                voice_style_hint: None,
            },
        ];

        let bus = vec![
            // Same harness + same 4-hex suffix (`c658`) under a different peer name
            RoutableSession {
                id: "agent-bus:agy-config-c658".to_string(),
                peer: "agy-config-c658".to_string(),
                harness: HarnessKind::Agy,
                host: "dev-box".to_string(),
                project: "config".to_string(),
                title: Some("VoxLoop".to_string()),
                nickname: Some("Nora".to_string()),
                source: SessionSource::AgentBus,
                listening: true,
                last_seen_at: newer,
                last_interaction_at: Some(older),
                last_voice_id: Some("af_heart".to_string()),
                assigned_voice: None,
                voice_label: None,
                voice_style_hint: None,
            },
            // Same harness + matching case-insensitive trimmed title
            RoutableSession {
                id: "agent-bus:claude-ws-9419".to_string(),
                peer: "claude-ws-9419".to_string(),
                harness: HarnessKind::Claude,
                host: "dev-box".to_string(),
                project: "ws".to_string(),
                title: Some("  main claude  ".to_string()),
                nickname: Some("Owen".to_string()),
                source: SessionSource::AgentBus,
                listening: false,
                last_seen_at: newer,
                last_interaction_at: None,
                last_voice_id: None,
                assigned_voice: None,
                voice_label: None,
                voice_style_hint: None,
            },
            // Different harness with same 4-hex suffix MUST NOT be merged
            RoutableSession {
                id: "agent-bus:claude-other-c658".to_string(),
                peer: "claude-other-c658".to_string(),
                harness: HarnessKind::Claude,
                host: "dev-box".to_string(),
                project: "other".to_string(),
                title: Some("Other Task".to_string()),
                nickname: None,
                source: SessionSource::AgentBus,
                listening: false,
                last_seen_at: older,
                last_interaction_at: None,
                last_voice_id: None,
                assigned_voice: None,
                voice_label: None,
                voice_style_hint: None,
            },
        ];

        let merged = merge_sessions(standalone, bus);
        assert_eq!(merged.len(), 3);

        let vi = merged.iter().find(|s| s.peer == "agy-config-c658").unwrap();
        assert_eq!(
            vi.source,
            SessionSource::AgentBus,
            "live agent-bus listener must win over non-listening standalone voxloop row"
        );
        assert!(vi.listening);
        assert_eq!(vi.last_seen_at, newer, "freshest last_seen_at must win");
        assert_eq!(vi.last_interaction_at, Some(older));
        assert_eq!(vi.title.as_deref(), Some("VoxLoop"));
        assert_eq!(vi.nickname.as_deref(), Some("Nora"));
        assert_eq!(vi.last_voice_id.as_deref(), Some("af_heart"));

        let mc = merged.iter().find(|s| s.peer == "claude-main-ws").unwrap();
        assert_eq!(mc.source, SessionSource::Voxloop);
        assert!(mc.listening);
        assert_eq!(mc.last_seen_at, newer);
        assert_eq!(mc.last_interaction_at, Some(newer));
        assert_eq!(mc.nickname.as_deref(), Some("Alex"));
        assert_eq!(mc.last_voice_id.as_deref(), Some("bm_george"));

        assert!(merged.iter().any(|s| s.peer == "claude-other-c658"));
    }

    #[test]
    fn merge_sessions_switches_to_agent_bus_when_standalone_not_listening_and_bus_listening() {
        let older = Utc::now() - chrono::Duration::minutes(10);
        let newer = Utc::now();

        let standalone = vec![
            RoutableSession {
                id: "voxloop:claude-main-ws".to_string(),
                peer: "claude-main-ws".to_string(),
                harness: HarnessKind::Claude,
                host: "dev-box".to_string(),
                project: "workspace".to_string(),
                title: Some("Main Claude".to_string()),
                nickname: Some("Alex".to_string()),
                source: SessionSource::Voxloop,
                listening: false,
                last_seen_at: older,
                last_interaction_at: Some(newer),
                last_voice_id: Some("bm_george".to_string()),
                assigned_voice: None,
                voice_label: None,
                voice_style_hint: None,
            },
            RoutableSession {
                id: "voxloop:agy-live-1234".to_string(),
                peer: "agy-live-1234".to_string(),
                harness: HarnessKind::Agy,
                host: "dev-box".to_string(),
                project: "".to_string(),
                title: None,
                nickname: None,
                source: SessionSource::Voxloop,
                listening: true,
                last_seen_at: older,
                last_interaction_at: None,
                last_voice_id: None,
                assigned_voice: None,
                voice_label: None,
                voice_style_hint: None,
            },
        ];

        let bus = vec![
            RoutableSession {
                id: "agent-bus:claude-main-ws".to_string(),
                peer: "claude-main-ws".to_string(),
                harness: HarnessKind::Claude,
                host: "dev-box".to_string(),
                project: "claude-main-ws".to_string(),
                title: None,
                nickname: None,
                source: SessionSource::AgentBus,
                listening: true,
                last_seen_at: newer,
                last_interaction_at: None,
                last_voice_id: None,
                assigned_voice: None,
                voice_label: None,
                voice_style_hint: None,
            },
            RoutableSession {
                id: "agent-bus:agy-live-1234".to_string(),
                peer: "agy-live-1234".to_string(),
                harness: HarnessKind::Agy,
                host: "dev-box".to_string(),
                project: "voxloop".to_string(),
                title: Some("VoxLoop".to_string()),
                nickname: None,
                source: SessionSource::AgentBus,
                listening: true,
                last_seen_at: newer,
                last_interaction_at: None,
                last_voice_id: None,
                assigned_voice: None,
                voice_label: None,
                voice_style_hint: None,
            },
        ];

        let merged = merge_sessions(standalone, bus);
        assert_eq!(merged.len(), 2);

        // Non-listening standalone Voxloop + live AgentBus => AgentBus wins, preserving standalone metadata.
        let main_claude = merged.iter().find(|s| s.peer == "claude-main-ws").unwrap();
        assert_eq!(main_claude.source, SessionSource::AgentBus);
        assert_eq!(main_claude.id, "agent-bus:claude-main-ws");
        assert!(main_claude.listening);
        assert_eq!(main_claude.project, "workspace");
        assert_eq!(main_claude.title.as_deref(), Some("Main Claude"));
        assert_eq!(main_claude.nickname.as_deref(), Some("Alex"));
        assert_eq!(main_claude.last_voice_id.as_deref(), Some("bm_george"));
        assert_eq!(main_claude.last_seen_at, newer);

        // Live standalone Voxloop + live AgentBus => Voxloop wins, preserving missing title/project from bus.
        let agy_live = merged.iter().find(|s| s.peer == "agy-live-1234").unwrap();
        assert_eq!(agy_live.source, SessionSource::Voxloop);
        assert_eq!(agy_live.id, "voxloop:agy-live-1234");
        assert!(agy_live.listening);
        assert_eq!(agy_live.project, "voxloop");
        assert_eq!(agy_live.title.as_deref(), Some("VoxLoop"));
        assert_eq!(agy_live.last_seen_at, newer);
    }

    #[test]
    fn parses_agent_bus_send_json_fields_and_fallbacks() {
        let res = parse_agent_bus_send_json(br#"{"id":"bus-42","recipient_listening":true}"#);
        assert_eq!(res.id, "bus-42");
        assert!(res.recipient_listening);

        let numeric_id = parse_agent_bus_send_json(br#"{"id":77,"listening":true}"#);
        assert_eq!(numeric_id.id, "77");
        assert!(numeric_id.recipient_listening);

        let empty = parse_agent_bus_send_json(b"");
        assert!(empty.id.starts_with("disp-"));
        assert!(!empty.recipient_listening);
    }
}
