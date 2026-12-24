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
    host: Option<String>,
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
        let resolved_host = peer
            .host
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(host)
            .to_string();

        sessions.push(RoutableSession {
            id: format!("agent-bus:{name}"),
            peer: name.to_string(),
            harness,
            host: resolved_host,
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

const GENERIC_SESSION_TITLES: &[&str] = &[
    "scratch",
    "tmp",
    "home",
    "workspace",
    "work",
    "code",
    "dev",
    "projects",
    "src",
    "untitled",
    "session",
    "new session",
    "agent",
    "default",
    "main",
    "chat",
    "claude",
    "claude code",
    "codex",
    "opencode",
    "antigravity",
    "agy",
];

pub(crate) fn normalized_host(host: &str) -> Option<String> {
    let trimmed = host.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("unknown") {
        None
    } else {
        Some(trimmed.to_ascii_lowercase())
    }
}

/// Extract a trailing `-[0-9a-f]{4,8}` session suffix while rejecting non-hex words,
/// all-alpha hex English words (`-cafe`, `-feed`, `-dead`), 5-8 digit numeric IDs/dates
/// (`-20261224`, `-12345`), and generic 4-digit years/counters (`-2026`, `-0001`).
pub(crate) fn extract_session_hex_suffix(peer: &str) -> Option<String> {
    let trimmed = peer.trim();
    let (prefix, suffix) = trimmed.rsplit_once('-')?;
    if prefix.is_empty() || !(4..=8).contains(&suffix.len()) {
        return None;
    }
    if !suffix.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    if !suffix.bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    if suffix.bytes().all(|b| b.is_ascii_digit()) {
        if suffix.len() != 4 {
            return None;
        }
        if let Ok(num) = suffix.parse::<u16>()
            && ((1900..=2099).contains(&num) || num < 100)
        {
            return None;
        }
    }
    Some(suffix.to_ascii_lowercase())
}

fn normalized_non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
}

pub(crate) fn normalized_dedupe_title(title: Option<&str>) -> Option<String> {
    let raw = title?.trim();
    if raw.is_empty() {
        return None;
    }
    let collapsed = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    if collapsed.len() < 3 || GENERIC_SESSION_TITLES.contains(&collapsed.as_str()) {
        None
    } else {
        Some(collapsed)
    }
}

pub(crate) fn agent_bus_candidate_rank(
    s: &RoutableSession,
    has_explicit_nickname: bool,
    has_explicit_voice: bool,
) -> (
    bool,
    bool,
    bool,
    DateTime<Utc>,
    bool,
    DateTime<Utc>,
    std::cmp::Reverse<usize>,
    std::cmp::Reverse<&str>,
) {
    let freshest = s
        .last_interaction_at
        .map_or(s.last_seen_at, |ts| ts.max(s.last_seen_at));
    (
        s.listening,
        has_explicit_nickname,
        has_explicit_voice,
        freshest,
        s.last_interaction_at.is_some(),
        s.last_seen_at,
        std::cmp::Reverse(s.peer.len()),
        std::cmp::Reverse(s.peer.as_str()),
    )
}

pub(crate) fn sort_merged_sessions(sessions: &mut [RoutableSession]) {
    let source_rank = |src: SessionSource| match src {
        SessionSource::Voxloop => 0u8,
        SessionSource::AgentBus => 1u8,
    };
    sessions.sort_by(|a, b| {
        b.listening
            .cmp(&a.listening)
            .then_with(|| b.last_seen_at.cmp(&a.last_seen_at))
            .then_with(|| source_rank(a.source).cmp(&source_rank(b.source)))
            .then_with(|| a.peer.cmp(&b.peer))
    });
}

fn has_voxloop_identity(session: &RoutableSession) -> bool {
    normalized_non_empty(session.nickname.as_deref()).is_some()
        || session.last_voice_id.is_some()
        || session.last_interaction_at.is_some()
}

fn is_same_live_session(a: &RoutableSession, b: &RoutableSession) -> bool {
    if a.peer == b.peer {
        return true;
    }
    if a.harness != b.harness {
        return false;
    }
    let (Some(ha), Some(hb)) = (normalized_host(&a.host), normalized_host(&b.host)) else {
        return false;
    };
    if ha != hb {
        return false;
    }
    if let (Some(ta), Some(tb)) = (
        normalized_dedupe_title(a.title.as_deref()),
        normalized_dedupe_title(b.title.as_deref()),
    ) && ta == tb
    {
        return true;
    }
    if let (Some(sa), Some(sb)) = (
        extract_session_hex_suffix(&a.peer),
        extract_session_hex_suffix(&b.peer),
    ) && sa == sb
    {
        return true;
    }
    false
}

fn merge_duplicate_sessions(
    a: RoutableSession,
    b: RoutableSession,
    a_is_native_backed: bool,
) -> RoutableSession {
    let same_peer = a.peer == b.peer;
    let a_is_primary = if same_peer {
        match (a.source, b.source) {
            (SessionSource::Voxloop, SessionSource::AgentBus) => a.listening || !b.listening,
            (SessionSource::AgentBus, SessionSource::Voxloop) => a.listening && !b.listening,
            _ => agent_bus_candidate_rank(&a, false, false)
                >= agent_bus_candidate_rank(&b, false, false),
        }
    } else if a_is_native_backed && b.source == SessionSource::AgentBus {
        // Keep canonical native-backed sessions primary over shadow agent-bus peers.
        // Only allow a live agent-bus peer to supersede an idle native VoxLoop row with a
        // different name when the native row has no VoxLoop identity/history and the bus peer
        // explicitly carries VoxLoop identity/history.
        !(a.source == SessionSource::Voxloop
            && !a.listening
            && b.listening
            && !has_voxloop_identity(&a)
            && has_voxloop_identity(&b))
    } else if !a_is_native_backed
        && a.source == SessionSource::AgentBus
        && b.source == SessionSource::Voxloop
    {
        !b.listening && a.listening && !has_voxloop_identity(&b) && has_voxloop_identity(&a)
    } else {
        agent_bus_candidate_rank(&a, false, false) >= agent_bus_candidate_rank(&b, false, false)
    };

    let (mut primary, secondary) = if a_is_primary { (a, b) } else { (b, a) };

    if same_peer {
        primary.listening = primary.listening || secondary.listening;
    }
    if primary.harness == HarnessKind::Other && secondary.harness != HarnessKind::Other {
        primary.harness = secondary.harness;
    }
    if normalized_host(&primary.host).is_none() && normalized_host(&secondary.host).is_some() {
        primary.host = secondary.host;
    }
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
    if normalized_non_empty(primary.title.as_deref()).is_none()
        && normalized_non_empty(secondary.title.as_deref()).is_some()
    {
        primary.title = secondary.title;
    }
    if normalized_non_empty(primary.nickname.as_deref()).is_none()
        && normalized_non_empty(secondary.nickname.as_deref()).is_some()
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
/// Pairs exact-peer matches first so a canonical native VoxLoop session always merges with its
/// own `agent-bus` entry before cross-peer deduplication runs. Cross-peer duplicates on the same
/// `(harness, normalized_host)` with matching non-generic title or trailing 4-8 hex session suffix
/// are merged without letting bare shadow `agent-bus` peers hijack canonical native sessions;
/// metadata (`harness`, `host`, `title`, `nickname`, `project`, `last_voice_id`, freshest
/// `last_seen_at`, freshest `last_interaction_at`) is preserved.
pub fn merge_sessions(
    standalone: Vec<RoutableSession>,
    agent_bus: Vec<RoutableSession>,
) -> Vec<RoutableSession> {
    let mut merged: Vec<RoutableSession> = Vec::with_capacity(standalone.len() + agent_bus.len());
    let mut native_backed_peers = std::collections::HashSet::with_capacity(standalone.len());

    // Pass 1: preserve every standalone native VoxLoop session.
    for session in standalone {
        native_backed_peers.insert(session.peer.clone());
        merged.push(session);
    }

    // Pass 2: merge exact-peer matches first so an idle standalone session pairs with its own
    // live agent-bus peer before any alphabetically-earlier shadow peer is considered.
    let mut remaining_bus = Vec::with_capacity(agent_bus.len());
    for session in agent_bus {
        if let Some(pos) = merged.iter().position(|existing| existing.peer == session.peer) {
            let existing = merged.swap_remove(pos);
            let is_native = native_backed_peers.contains(&existing.peer);
            let combined = merge_duplicate_sessions(existing, session, is_native);
            if is_native {
                native_backed_peers.insert(combined.peer.clone());
            }
            merged.push(combined);
        } else {
            remaining_bus.push(session);
        }
    }

    // Pass 3: merge remaining agent-bus-only peers against same live session (host-scoped
    // suffix/title match) or collapse duplicate agent-bus-only shadows to the best candidate.
    for session in remaining_bus {
        if let Some(pos) = merged
            .iter()
            .position(|existing| is_same_live_session(existing, &session))
        {
            let existing = merged.swap_remove(pos);
            let is_native = existing.source == SessionSource::Voxloop
                || native_backed_peers.contains(&existing.peer);
            let combined = merge_duplicate_sessions(existing, session, is_native);
            if is_native && combined.source == SessionSource::Voxloop {
                native_backed_peers.insert(combined.peer.clone());
            }
            merged.push(combined);
        } else {
            merged.push(session);
        }
    }

    sort_merged_sessions(&mut merged);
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

    #[test]
    fn parses_agent_bus_remote_host_when_present() {
        let json = br#"{
            "peers": [
                {
                    "name": "claude-game-2a58",
                    "kind": "claude",
                    "title": "Alpha Project",
                    "host": "remote-dev",
                    "status": "listening",
                    "cwd": "/workspace/game",
                    "last_seen": "2026-05-01T12:00:00Z"
                }
            ]
        }"#;
        let sessions = parse_agent_bus_list_json(json, "local-box").unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].host, "remote-dev");
    }

    #[test]
    fn merge_sessions_prevents_shadow_agent_bus_peer_from_hijacking_idle_voxloop_session() {
        let older = Utc::now() - chrono::Duration::minutes(2);
        let newer = Utc::now();

        let standalone = vec![RoutableSession {
            id: "voxloop:claude-game-2a58".to_string(),
            peer: "claude-game-2a58".to_string(),
            harness: HarnessKind::Claude,
            host: "devbox".to_string(),
            project: "game".to_string(),
            title: Some("Alpha Project".to_string()),
            nickname: None,
            source: SessionSource::Voxloop,
            listening: false,
            last_seen_at: older,
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        }];

        // Shadow peer sorts alphabetically BEFORE canonical peer and has a newer last_seen_at.
        let bus = vec![
            RoutableSession {
                id: "agent-bus:claude-films-2a58".to_string(),
                peer: "claude-films-2a58".to_string(),
                harness: HarnessKind::Claude,
                host: "devbox".to_string(),
                project: "films".to_string(),
                title: Some("Alpha Project".to_string()),
                nickname: None,
                source: SessionSource::AgentBus,
                listening: true,
                last_seen_at: newer + chrono::Duration::milliseconds(5),
                last_interaction_at: None,
                last_voice_id: None,
                assigned_voice: None,
                voice_label: None,
                voice_style_hint: None,
            },
            RoutableSession {
                id: "agent-bus:claude-game-2a58".to_string(),
                peer: "claude-game-2a58".to_string(),
                harness: HarnessKind::Claude,
                host: "devbox".to_string(),
                project: "game".to_string(),
                title: Some("Alpha Project".to_string()),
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

        let merged = merge_sessions(standalone.clone(), bus);
        assert_eq!(merged.len(), 1);
        assert_eq!(
            merged[0].peer, "claude-game-2a58",
            "exact peer must merge first and never be hijacked by alphabetically earlier shadow"
        );
        assert!(merged[0].listening);

        // Even when the canonical peer is NOT on agent-bus at all, a bare shadow peer must not hijack it.
        let bare_shadow_only = vec![RoutableSession {
            id: "agent-bus:claude-films-2a58".to_string(),
            peer: "claude-films-2a58".to_string(),
            harness: HarnessKind::Claude,
            host: "devbox".to_string(),
            project: "films".to_string(),
            title: Some("Alpha Project".to_string()),
            nickname: None,
            source: SessionSource::AgentBus,
            listening: true,
            last_seen_at: newer,
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        }];
        let merged_no_exact = merge_sessions(standalone, bare_shadow_only);
        assert_eq!(merged_no_exact.len(), 1);
        assert_eq!(merged_no_exact[0].peer, "claude-game-2a58");
        assert_eq!(merged_no_exact[0].source, SessionSource::Voxloop);
        assert!(!merged_no_exact[0].listening);
    }

    #[test]
    fn merge_sessions_backfills_unknown_harness_and_host_before_shadow_dedupe() {
        let now = Utc::now();
        let standalone = vec![RoutableSession {
            id: "voxloop:claude-game-2a58".to_string(),
            peer: "claude-game-2a58".to_string(),
            harness: HarnessKind::Other,
            host: "unknown".to_string(),
            project: "claude-game-2a58".to_string(),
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
                id: "agent-bus:claude-films-2a58".to_string(),
                peer: "claude-films-2a58".to_string(),
                harness: HarnessKind::Claude,
                host: "devbox".to_string(),
                project: "films".to_string(),
                title: Some("Alpha Project".to_string()),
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
            RoutableSession {
                id: "agent-bus:claude-game-2a58".to_string(),
                peer: "claude-game-2a58".to_string(),
                harness: HarnessKind::Claude,
                host: "devbox".to_string(),
                project: "game".to_string(),
                title: Some("Alpha Project".to_string()),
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
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].peer, "claude-game-2a58");
        assert_eq!(merged[0].source, SessionSource::Voxloop);
        assert_eq!(merged[0].harness, HarnessKind::Claude);
        assert_eq!(merged[0].host, "devbox");
        assert_eq!(merged[0].title.as_deref(), Some("Alpha Project"));
    }
}
