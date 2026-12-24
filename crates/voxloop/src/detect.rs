use crate::config::non_empty_env;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use voxloop_core::{HarnessKind, deterministic_voice_for_peer};

#[cfg(target_os = "linux")]
use std::fs;

const AGY_HTTP_TIMEOUT: Duration = Duration::from_millis(500);
const MAX_HTTP_RESPONSE_BYTES: u64 = 1024 * 1024;
const SUMMARY_MAX_CHARS: usize = 80;
const PROJECT_SLUG_MAX_CHARS: usize = 24;
#[cfg(target_os = "linux")]
const MAX_PROC_ANCESTOR_HOPS: usize = 16;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DetectedSession {
    pub harness: Option<HarnessKind>,
    pub session_id: Option<String>,
    pub title: Option<String>,
    pub cwd: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentContext {
    pub agent_peer: String,
    pub harness: HarnessKind,
    pub host: String,
    pub project: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    pub voice_id: String,
}

#[derive(Debug, Default, Clone)]
pub struct ContextOverrides<'a> {
    pub peer: Option<&'a str>,
    pub project: Option<&'a str>,
    pub voice: Option<&'a str>,
}

pub fn detect_context(overrides: ContextOverrides<'_>) -> AgentContext {
    let session = detect_session();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let project_cache_path = session_projects_cache_path();
    let detected_project = resolve_stable_project(&session, &cwd, project_cache_path.as_deref());
    let env_peer = non_empty_env("VOXLOOP_PEER");
    let peer_cache_path = session_peers_cache_path();
    let resolved_peer = resolve_stable_peer(
        &session,
        overrides.peer,
        env_peer.as_deref(),
        peer_cache_path.as_deref(),
    );
    build_agent_context(
        session,
        detected_project,
        detect_hostname(),
        ContextOverrides {
            peer: resolved_peer.as_deref(),
            project: overrides.project,
            voice: overrides.voice,
        },
    )
}

const MAX_CACHED_SESSION_PROJECTS: usize = 256;
const MAX_CACHED_SESSION_PEERS: usize = 256;

fn session_cache_path(filename: &str) -> Option<PathBuf> {
    if let Some(xdg) = non_empty_env("XDG_CACHE_HOME") {
        return Some(PathBuf::from(xdg).join("voxloop").join(filename));
    }
    non_empty_env("HOME").map(|home| PathBuf::from(home).join(".cache/voxloop").join(filename))
}

fn session_projects_cache_path() -> Option<PathBuf> {
    session_cache_path("session-projects.json")
}

fn session_peers_cache_path() -> Option<PathBuf> {
    session_cache_path("session-peers.json")
}

fn read_cache_map(path: &Path) -> BTreeMap<String, String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn write_bounded_cache(path: &Path, cache: &mut BTreeMap<String, String>, max_entries: usize) {
    while cache.len() > max_entries {
        if let Some(first_key) = cache.keys().next().cloned() {
            cache.remove(&first_key);
        } else {
            break;
        }
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(serialized) = serde_json::to_string(cache) {
        let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
        if std::fs::write(&tmp, serialized).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

/// Resolve a stable project name for this session so changing working directories inside
/// a tool call (`cd some-subrepo && voxloop notify ...`) never splits one coding session
/// into multiple VoxLoop peers:
/// 1. Prefer the harness's canonical session `cwd` when reported (e.g. Claude Code's
///    `~/.claude/sessions/<pid>.json` `cwd` field).
/// 2. Otherwise, cache `(harness, session_id) -> initial_project` locally so repeated calls
///    from the same session reuse the first-observed project name.
fn resolve_stable_project(
    session: &DetectedSession,
    process_cwd: &Path,
    cache_path: Option<&Path>,
) -> String {
    if let Some(ref canonical_cwd) = session.cwd
        && canonical_cwd.is_dir()
    {
        return detect_project_name(canonical_cwd);
    }

    let Some(sid) = session
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return detect_project_name(process_cwd);
    };

    let harness = session.harness.unwrap_or(HarnessKind::Other).as_str();
    let key = format!("{harness}:{sid}");

    if let Some(path) = cache_path {
        let mut cache = read_cache_map(path);
        if let Some(existing) = cache.get(&key).map(|s| s.trim()).filter(|s| !s.is_empty()) {
            return existing.to_string();
        }
        let project = detect_project_name(process_cwd);
        cache.insert(key, project.clone());
        write_bounded_cache(path, &mut cache, MAX_CACHED_SESSION_PROJECTS);
        return project;
    }

    detect_project_name(process_cwd)
}

fn peer_matches_harness(peer: &str, detected_harness: HarnessKind) -> bool {
    harness_from_peer_prefix(peer).is_none_or(|h| h == detected_harness)
}

/// Resolve the effective peer override for this session, caching explicit same-harness
/// overrides per `(harness, session_id)` so subsequent subcommands without `--peer`
/// (e.g. `voxloop window screenshot`) stay attached to the same thread.
///
/// Cross-harness guard: when a parent session (e.g. Antigravity) passes `--peer opencode-foo`
/// on behalf of another harness, the mismatching prefix prevents polluting the parent's
/// cached peer.
fn resolve_stable_peer(
    session: &DetectedSession,
    flag_peer: Option<&str>,
    env_peer: Option<&str>,
    cache_path: Option<&Path>,
) -> Option<String> {
    let explicit_peer = flag_peer
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(sanitize_peer_name)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            env_peer
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(sanitize_peer_name)
                .filter(|s| !s.is_empty())
        });

    let detected_harness = session.harness.unwrap_or(HarnessKind::Other);
    let sid = session
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(peer) = explicit_peer {
        if let (Some(sid), Some(path)) = (sid, cache_path)
            && peer_matches_harness(&peer, detected_harness)
        {
            let key = format!("{}:{sid}", detected_harness.as_str());
            let mut cache = read_cache_map(path);
            if cache.get(&key).map(String::as_str) != Some(peer.as_str()) {
                cache.insert(key, peer.clone());
                write_bounded_cache(path, &mut cache, MAX_CACHED_SESSION_PEERS);
            }
        }
        return Some(peer);
    }

    let (Some(sid), Some(path)) = (sid, cache_path) else {
        return None;
    };

    let key = format!("{}:{sid}", detected_harness.as_str());
    let cache = read_cache_map(path);
    cache
        .get(&key)
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(sanitize_peer_name)
        .filter(|s| !s.is_empty())
        .filter(|cached| peer_matches_harness(cached, detected_harness))
}

fn harness_from_peer_prefix(peer: &str) -> Option<HarnessKind> {
    let lower = peer.to_ascii_lowercase();
    if lower == "opencode" || lower.starts_with("opencode-") {
        Some(HarnessKind::Opencode)
    } else if lower == "claude" || lower.starts_with("claude-") {
        Some(HarnessKind::Claude)
    } else if lower == "hermes" || lower.starts_with("hermes-") {
        Some(HarnessKind::Hermes)
    } else if lower == "agy" || lower.starts_with("agy-") {
        Some(HarnessKind::Agy)
    } else {
        None
    }
}

fn build_agent_context(
    session: DetectedSession,
    detected_project: String,
    host: String,
    overrides: ContextOverrides<'_>,
) -> AgentContext {
    let detected_harness = session.harness.unwrap_or(HarnessKind::Other);

    let project = overrides
        .project
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or(detected_project);

    let auto_peer = derive_peer_name(detected_harness, &project, session.session_id.as_deref());
    let custom_peer = overrides
        .peer
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(sanitize_peer_name)
        .filter(|s| !s.is_empty());

    let (agent_peer, harness, session_id, session_title) = match custom_peer {
        Some(peer) if peer != auto_peer => {
            // An explicit `--peer` that differs from the auto-detected parent session must
            // never inherit the parent's conversation ID or title (e.g. a child OpenCode
            // session spawned from Antigravity must not borrow the parent's Antigravity title).
            let resolved_harness = harness_from_peer_prefix(&peer).unwrap_or(detected_harness);
            (peer, resolved_harness, None, None)
        }
        Some(peer) => (peer, detected_harness, session.session_id, session.title),
        None => (auto_peer, detected_harness, session.session_id, session.title),
    };

    let voice_id = overrides
        .voice
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| deterministic_voice_for_peer(&agent_peer).to_string());

    AgentContext {
        agent_peer,
        harness,
        host,
        project,
        session_id,
        session_title,
        voice_id,
    }
}

#[derive(Debug, Default)]
struct HarnessEnvSignals {
    agy_conv_id: Option<String>,
    agy_addr: Option<String>,
    agy_csrf: Option<String>,
    claude_env: bool,
    opencode_sid: Option<String>,
    opencode_env: bool,
    hermes_sid: Option<String>,
    hermes_env: bool,
}

impl HarnessEnvSignals {
    fn from_process_env() -> Self {
        Self {
            agy_conv_id: non_empty_env("ANTIGRAVITY_CONVERSATION_ID"),
            agy_addr: non_empty_env("ANTIGRAVITY_LS_ADDRESS"),
            agy_csrf: non_empty_env("ANTIGRAVITY_CSRF_TOKEN"),
            claude_env: non_empty_env("CLAUDECODE").is_some()
                || non_empty_env("CLAUDE_CODE_ENTRYPOINT").is_some(),
            opencode_sid: non_empty_env("OPENCODE_SESSION_ID"),
            opencode_env: non_empty_env("OPENCODE").is_some(),
            hermes_sid: non_empty_env("HERMES_SESSION_ID"),
            hermes_env: non_empty_env("HERMES_AGENT").is_some(),
        }
    }

    fn has_inner_cli_harness(&self) -> bool {
        self.opencode_sid.is_some()
            || self.opencode_env
            || self.claude_env
            || self.hermes_sid.is_some()
            || self.hermes_env
    }
}

pub fn detect_session() -> DetectedSession {
    let env = HarnessEnvSignals::from_process_env();

    // 1. On Linux, walk /proc ancestors closest-parent-first so a nested child harness
    //    (e.g. OpenCode or Claude Code spawned from an Antigravity shell inheriting
    //    ANTIGRAVITY_*) always wins over a more distant parent harness.
    if let Some(proc_detected) = detect_closest_harness_from_proc(&env) {
        return proc_detected;
    }

    detect_session_from_env(&env, fetch_antigravity_title)
}

fn detect_session_from_env<F>(env: &HarnessEnvSignals, fetch_agy_title: F) -> DetectedSession
where
    F: FnOnce(&str, &str, Option<&str>) -> Option<String>,
{
    // Inner / CLI harnesses take precedence over Antigravity because Antigravity shells
    // commonly spawn OpenCode, Claude Code, or Hermes child processes that inherit
    // ANTIGRAVITY_* env vars.

    // 1. OpenCode
    if env.opencode_sid.is_some() || env.opencode_env {
        return DetectedSession {
            harness: Some(HarnessKind::Opencode),
            session_id: env.opencode_sid.clone(),
            title: None,
            cwd: None,
        };
    }

    // 2. Claude Code
    if env.claude_env {
        return DetectedSession {
            harness: Some(HarnessKind::Claude),
            session_id: None,
            title: None,
            cwd: None,
        };
    }

    // 3. Hermes
    if env.hermes_sid.is_some() || env.hermes_env {
        return DetectedSession {
            harness: Some(HarnessKind::Hermes),
            session_id: env.hermes_sid.clone(),
            title: None,
            cwd: None,
        };
    }

    // 4. Antigravity
    if env.agy_conv_id.is_some() || env.agy_addr.is_some() {
        let title = match (env.agy_addr.as_deref(), env.agy_conv_id.as_deref()) {
            (Some(addr), Some(conv_id)) => fetch_agy_title(addr, conv_id, env.agy_csrf.as_deref()),
            _ => None,
        };
        return DetectedSession {
            harness: Some(HarnessKind::Agy),
            session_id: env.agy_conv_id.clone(),
            title,
            cwd: None,
        };
    }

    // 5. Fallback
    DetectedSession {
        harness: Some(HarnessKind::Other),
        session_id: None,
        title: None,
        cwd: None,
    }
}

/// Worktree-aware project name via `git rev-parse --path-format=absolute --git-common-dir`,
/// falling back to the `cwd` basename.
pub fn detect_project_name(cwd: &Path) -> String {
    if let Some(name) = git_common_project_name(cwd) {
        return name;
    }
    cwd.file_name()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| "unknown".to_string())
}

fn git_common_project_name(cwd: &Path) -> Option<String> {
    let output = Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(cwd)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8(output.stdout).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    project_name_from_git_common_dir(Path::new(trimmed))
}

fn project_name_from_git_common_dir(common_dir: &Path) -> Option<String> {
    let name = if common_dir.file_name().and_then(|s| s.to_str()) == Some(".git") {
        common_dir
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
    } else {
        common_dir
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.strip_suffix(".git").unwrap_or(s))
    };

    name.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub fn detect_hostname() -> String {
    #[cfg(unix)]
    if let Ok(content) = std::fs::read_to_string("/etc/hostname") {
        let host = content.trim();
        if !host.is_empty() {
            return host.to_string();
        }
    }

    if let Ok(output) = Command::new("hostname").output()
        && output.status.success()
        && let Ok(stdout) = String::from_utf8(output.stdout)
    {
        let host = stdout.trim();
        if !host.is_empty() {
            return host.to_string();
        }
    }

    if let Some(host) = non_empty_env("HOSTNAME").or_else(|| non_empty_env("COMPUTERNAME")) {
        return host;
    }

    "localhost".to_string()
}

/// Builds `{harness}-{project_slug}-{4char_session_id}` (sanitized to `[a-z0-9._-]`).
pub fn derive_peer_name(
    harness: HarnessKind,
    project: &str,
    session_id: Option<&str>,
) -> String {
    let prefix = harness.as_str();
    let project_slug = slugify_project(project);

    let short_id: Option<String> = session_id.and_then(|sid| {
        let id: String = sid
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(4)
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if id.is_empty() { None } else { Some(id) }
    });

    match short_id {
        Some(id) => format!("{prefix}-{project_slug}-{id}"),
        None => format!("{prefix}-{project_slug}"),
    }
}

pub fn sanitize_peer_name(raw: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in raw.trim().chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase()
            || lower.is_ascii_digit()
            || lower == '.'
            || lower == '_'
            || lower == '-'
        {
            if lower == '-' {
                if !last_dash && !out.is_empty() {
                    out.push('-');
                    last_dash = true;
                }
            } else {
                out.push(lower);
                last_dash = false;
            }
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

fn slugify_project(project: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in project.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
            slug.push(lower);
            last_dash = false;
        } else if !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.len() > PROJECT_SLUG_MAX_CHARS {
        slug.truncate(PROJECT_SLUG_MAX_CHARS);
        while slug.ends_with('-') {
            slug.pop();
        }
    }
    if slug.is_empty() {
        slug.push_str("session");
    }
    slug
}

pub fn fetch_antigravity_title(
    raw_addr: &str,
    conversation_id: &str,
    csrf_token: Option<&str>,
) -> Option<String> {
    let trimmed = raw_addr.trim();
    if trimmed.starts_with("https://") {
        return None;
    }
    let addr = trimmed
        .strip_prefix("http://")
        .unwrap_or(trimmed)
        .trim_end_matches('/');
    if addr.is_empty() {
        return None;
    }

    let addrs = addr.to_socket_addrs().ok()?;
    let mut stream = None;
    for sock_addr in addrs {
        if let Ok(s) = TcpStream::connect_timeout(&sock_addr, AGY_HTTP_TIMEOUT) {
            stream = Some(s);
            break;
        }
    }
    let mut stream = stream?;
    stream.set_read_timeout(Some(AGY_HTTP_TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(AGY_HTTP_TIMEOUT)).ok()?;

    let body = serde_json::json!({ "conversationId": conversation_id }).to_string();
    let mut req = format!(
        "POST /product.v1.ConversationService/GetConversation HTTP/1.1\r\n\
         Host: {addr}\r\n\
         Content-Type: application/json\r\n\
         Connect-Protocol-Version: 1\r\n"
    );
    if let Some(token) = csrf_token {
        req.push_str(&format!("x-antigravity-csrf-token: {token}\r\n"));
    }
    req.push_str(&format!(
        "Content-Length: {}\r\n\
         Connection: close\r\n\
         \r\n\
         {body}",
        body.len()
    ));

    stream.write_all(req.as_bytes()).ok()?;
    stream.flush().ok()?;

    let mut response = Vec::new();
    let read_res = stream
        .take(MAX_HTTP_RESPONSE_BYTES)
        .read_to_end(&mut response);
    if read_res.is_err() && response.is_empty() {
        return None;
    }

    parse_antigravity_http_response(&response)
}

fn parse_antigravity_http_response(response: &[u8]) -> Option<String> {
    let header_end = response.windows(4).position(|w| w == b"\r\n\r\n")?;
    let header_str = std::str::from_utf8(&response[..header_end]).ok()?;
    let raw_body = &response[header_end + 4..];

    let mut lines = header_str.split("\r\n");
    let status_line = lines.next()?;
    let status_code: u16 = status_line.split_whitespace().nth(1)?.parse().ok()?;
    if status_code != 200 {
        return None;
    }

    let is_chunked = lines.any(|line| {
        line.split_once(':').is_some_and(|(k, v)| {
            k.trim().eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
        })
    });

    let body_bytes = if is_chunked {
        decode_chunked(raw_body)?
    } else {
        raw_body.to_vec()
    };

    let json: Value = serde_json::from_slice(&body_bytes).ok()?;
    json.pointer("/annotations/title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            json.pointer("/state/summary")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|summary| truncate_chars(summary, SUMMARY_MAX_CHARS))
        })
}

fn decode_chunked(mut input: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let crlf = input.windows(2).position(|w| w == b"\r\n")?;
        let size_line = std::str::from_utf8(&input[..crlf]).ok()?;
        let size_hex = size_line.split(';').next()?.trim();
        let size = usize::from_str_radix(size_hex, 16).ok()?;
        input = &input[crlf + 2..];
        if size == 0 {
            break;
        }
        if input.len() < size + 2 || &input[size..size + 2] != b"\r\n" {
            return None;
        }
        out.extend_from_slice(&input[..size]);
        input = &input[size + 2..];
    }
    Some(out)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    if max_chars == 0 {
        return String::new();
    }
    let prefix: String = s.chars().take(max_chars - 1).collect();
    format!("{}…", prefix.trim_end())
}

#[cfg(target_os = "linux")]
fn claude_sessions_dir() -> Option<PathBuf> {
    non_empty_env("HOME").map(|home| PathBuf::from(home).join(".claude/sessions"))
}

#[cfg(target_os = "linux")]
fn read_comm_from_proc(pid: u32) -> Option<String> {
    let raw = fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_ascii_lowercase())
    }
}

#[cfg(target_os = "linux")]
fn detect_closest_harness_from_proc(env: &HarnessEnvSignals) -> Option<DetectedSession> {
    let claude_dir = claude_sessions_dir().filter(|d| d.is_dir());

    let mut pid = std::process::id();
    for _ in 0..MAX_PROC_ANCESTOR_HOPS {
        let ppid = read_ppid_from_proc(pid)?;
        if ppid <= 1 || ppid == pid {
            break;
        }
        if let Some(ref sessions_dir) = claude_dir
            && let Some(session) = read_claude_session_file(sessions_dir, ppid)
        {
            return Some(session);
        }
        if let Some(comm) = read_comm_from_proc(ppid) {
            if comm == "opencode" || comm.starts_with("opencode-") {
                return Some(DetectedSession {
                    harness: Some(HarnessKind::Opencode),
                    session_id: env.opencode_sid.clone(),
                    title: None,
                    cwd: None,
                });
            }
            if comm == "hermes" {
                return Some(DetectedSession {
                    harness: Some(HarnessKind::Hermes),
                    session_id: env.hermes_sid.clone(),
                    title: None,
                    cwd: None,
                });
            }
            if (comm == "agy" || comm == "antigravity" || comm.starts_with("language_server"))
                && !env.has_inner_cli_harness()
                && (env.agy_conv_id.is_some() || env.agy_addr.is_some())
            {
                let title = match (env.agy_addr.as_deref(), env.agy_conv_id.as_deref()) {
                    (Some(addr), Some(conv_id)) => {
                        fetch_antigravity_title(addr, conv_id, env.agy_csrf.as_deref())
                    }
                    _ => None,
                };
                return Some(DetectedSession {
                    harness: Some(HarnessKind::Agy),
                    session_id: env.agy_conv_id.clone(),
                    title,
                    cwd: None,
                });
            }
        }
        pid = ppid;
    }
    None
}

#[cfg(not(target_os = "linux"))]
fn detect_closest_harness_from_proc(_env: &HarnessEnvSignals) -> Option<DetectedSession> {
    None
}

#[cfg(target_os = "linux")]
fn read_ppid_from_proc(pid: u32) -> Option<u32> {
    let content = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_ppid_from_proc_stat(&content)
}

pub fn parse_ppid_from_proc_stat(stat: &str) -> Option<u32> {
    let after_comm = stat.rsplit_once(')')?.1;
    let mut fields = after_comm.split_whitespace();
    let _state = fields.next()?;
    fields.next()?.parse::<u32>().ok()
}

pub fn read_claude_session_file(sessions_dir: &Path, pid: u32) -> Option<DetectedSession> {
    let path = sessions_dir.join(format!("{pid}.json"));
    let content = std::fs::read_to_string(&path).ok()?;
    let json: Value = serde_json::from_str(&content).ok()?;

    let session_id = json
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let title = json
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let cwd = json
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    Some(DetectedSession {
        harness: Some(HarnessKind::Claude),
        session_id,
        title,
        cwd,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn derives_and_sanitizes_peer_names() {
        assert_eq!(
            derive_peer_name(HarnessKind::Agy, "voxloop", Some("3d99fc29-277b")),
            "agy-voxloop-3d99"
        );
        assert_eq!(
            derive_peer_name(HarnessKind::Claude, "My__App!!", Some("816E-abcd")),
            "claude-my-app-816e"
        );
        assert_eq!(
            derive_peer_name(HarnessKind::Opencode, "billing-service", None),
            "opencode-billing-service"
        );
        assert_eq!(
            derive_peer_name(HarnessKind::Hermes, "---", Some("----")),
            "hermes-session"
        );
        assert_eq!(
            sanitize_peer_name("Worker_1.prod/extra!"),
            "worker_1.prod-extra"
        );
    }

    #[test]
    fn parses_git_common_dir_for_normal_worktree_and_bare_repos() {
        assert_eq!(
            project_name_from_git_common_dir(Path::new("/srv/dev/billing-api/.git")),
            Some("billing-api".to_string())
        );
        assert_eq!(
            project_name_from_git_common_dir(Path::new("/srv/repos/billing-api.git")),
            Some("billing-api".to_string())
        );
    }

    #[test]
    fn proc_stat_parses_ppid_with_spaces_and_parens_in_comm() {
        let stat = "4242 (node (claude code)) S 1337 4242 1337 0 -1 4194304";
        assert_eq!(parse_ppid_from_proc_stat(stat), Some(1337));
    }

    #[test]
    fn reads_claude_session_json_file() {
        let dir = std::env::temp_dir().join(format!(
            "voxloop-claude-session-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let session_path = dir.join("4242.json");
        std::fs::write(
            &session_path,
            r#"{"sessionId":"abc12345-dead-beef","name":"Refactor auth middleware"}"#,
        )
        .unwrap();

        let detected = read_claude_session_file(&dir, 4242).expect("detected claude session");
        assert_eq!(detected.harness, Some(HarnessKind::Claude));
        assert_eq!(
            detected.session_id.as_deref(),
            Some("abc12345-dead-beef")
        );
        assert_eq!(
            detected.title.as_deref(),
            Some("Refactor auth middleware")
        );
        assert!(read_claude_session_file(&dir, 9999).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fetches_antigravity_title_over_mock_rpc_with_csrf_header() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();

            assert!(req.starts_with("POST /product.v1.ConversationService/GetConversation HTTP/1.1"));
            assert!(req.contains("x-antigravity-csrf-token: secret-csrf"));
            assert!(req.contains("\"conversationId\":\"conv-9876\""));

            let body = serde_json::json!({
                "annotations": { "title": "Fix checkout retry loop" }
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(resp.as_bytes()).unwrap();
            stream.flush().unwrap();
        });

        let title = fetch_antigravity_title(
            &format!("http://{addr}"),
            "conv-9876",
            Some("secret-csrf"),
        );
        server.join().unwrap();
        assert_eq!(title.as_deref(), Some("Fix checkout retry loop"));
    }

    #[test]
    fn antigravity_chunked_response_falls_back_to_truncated_summary() {
        let long_summary = "é".repeat(95);
        let body = serde_json::json!({
            "annotations": { "title": "   " },
            "state": { "summary": long_summary }
        })
        .to_string();
        let body_bytes = body.as_bytes();
        let mid = body_bytes.len() / 2;
        let mut chunked = Vec::new();
        chunked.extend_from_slice(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n");
        chunked.extend_from_slice(format!("{:x}\r\n", mid).as_bytes());
        chunked.extend_from_slice(&body_bytes[..mid]);
        chunked.extend_from_slice(format!("\r\n{:x}\r\n", body_bytes.len() - mid).as_bytes());
        chunked.extend_from_slice(&body_bytes[mid..]);
        chunked.extend_from_slice(b"\r\n0\r\n\r\n");

        let title = parse_antigravity_http_response(&chunked).expect("parsed summary");
        assert_eq!(title.chars().count(), SUMMARY_MAX_CHARS);
        assert!(title.ends_with('…'));
    }

    #[test]
    fn inner_cli_harnesses_take_precedence_over_inherited_antigravity_env() {
        let opencode_in_agy = HarnessEnvSignals {
            agy_conv_id: Some("55e5-parent".to_string()),
            agy_addr: Some("http://127.0.0.1:9999".to_string()),
            opencode_sid: Some("ses_abc123".to_string()),
            opencode_env: true,
            ..Default::default()
        };
        let detected = detect_session_from_env(&opencode_in_agy, |_, _, _| {
            panic!("must not query parent Antigravity title when OpenCode env is set");
        });
        assert_eq!(detected.harness, Some(HarnessKind::Opencode));
        assert_eq!(detected.session_id.as_deref(), Some("ses_abc123"));
        assert!(detected.title.is_none());

        let opencode_flag_only = HarnessEnvSignals {
            agy_conv_id: Some("55e5-parent".to_string()),
            opencode_env: true,
            ..Default::default()
        };
        let detected_flag = detect_session_from_env(&opencode_flag_only, |_, _, _| None);
        assert_eq!(detected_flag.harness, Some(HarnessKind::Opencode));

        let claude_in_agy = HarnessEnvSignals {
            agy_conv_id: Some("55e5-parent".to_string()),
            claude_env: true,
            ..Default::default()
        };
        let detected_claude = detect_session_from_env(&claude_in_agy, |_, _, _| None);
        assert_eq!(detected_claude.harness, Some(HarnessKind::Claude));

        let hermes_in_agy = HarnessEnvSignals {
            agy_conv_id: Some("55e5-parent".to_string()),
            hermes_sid: Some("herm-99".to_string()),
            ..Default::default()
        };
        let detected_hermes = detect_session_from_env(&hermes_in_agy, |_, _, _| None);
        assert_eq!(detected_hermes.harness, Some(HarnessKind::Hermes));
        assert_eq!(detected_hermes.session_id.as_deref(), Some("herm-99"));

        let pure_agy = HarnessEnvSignals {
            agy_conv_id: Some("55e5-parent".to_string()),
            agy_addr: Some("http://127.0.0.1:9999".to_string()),
            ..Default::default()
        };
        let detected_agy =
            detect_session_from_env(&pure_agy, |_, _, _| Some("Main Session".to_string()));
        assert_eq!(detected_agy.harness, Some(HarnessKind::Agy));
        assert_eq!(detected_agy.title.as_deref(), Some("Main Session"));
    }

    #[test]
    fn explicit_custom_peer_drops_mismatched_parent_title_and_infers_harness() {
        let parent_agy = DetectedSession {
            harness: Some(HarnessKind::Agy),
            session_id: Some("55e5-parent".to_string()),
            title: Some("Parent Antigravity Session".to_string()),
            cwd: None,
        };
        let ctx = build_agent_context(
            parent_agy.clone(),
            "my-repo".to_string(),
            "devbox".to_string(),
            ContextOverrides {
                peer: Some("opencode-my-repo"),
                project: None,
                voice: None,
            },
        );
        assert_eq!(ctx.agent_peer, "opencode-my-repo");
        assert_eq!(ctx.harness, HarnessKind::Opencode);
        assert!(ctx.session_id.is_none());
        assert!(ctx.session_title.is_none());

        // Passing the same peer as auto-detected preserves the session title & harness.
        let same_ctx = build_agent_context(
            parent_agy,
            "my-repo".to_string(),
            "devbox".to_string(),
            ContextOverrides {
                peer: Some("agy-my-repo-55e5"),
                project: None,
                voice: None,
            },
        );
        assert_eq!(same_ctx.harness, HarnessKind::Agy);
        assert_eq!(
            same_ctx.session_title.as_deref(),
            Some("Parent Antigravity Session")
        );
    }

    #[test]
    fn stable_project_uses_claude_session_cwd_and_caches_per_session_across_cd() {
        let base = std::env::temp_dir().join(format!("voxloop-stable-proj-{}", std::process::id()));
        let root_game = base.join("game");
        let sub_repo = base.join("cat-ninja");
        let other_repo = base.join("other-repo");
        std::fs::create_dir_all(&root_game).unwrap();
        std::fs::create_dir_all(&sub_repo).unwrap();
        std::fs::create_dir_all(&other_repo).unwrap();

        // 1. Claude session with canonical `cwd` keeps "game" even when tool cd'd into "cat-ninja".
        let claude_dir = base.join("claude-sessions");
        std::fs::create_dir_all(&claude_dir).unwrap();
        std::fs::write(
            claude_dir.join("7777.json"),
            serde_json::json!({
                "sessionId": "2a582b59-abcd",
                "name": "WebGPU Game",
                "cwd": root_game.to_string_lossy(),
            })
            .to_string(),
        )
        .unwrap();
        let claude_session = read_claude_session_file(&claude_dir, 7777).expect("claude session");
        assert_eq!(claude_session.cwd.as_deref(), Some(root_game.as_path()));
        assert_eq!(
            resolve_stable_project(&claude_session, &sub_repo, None),
            "game"
        );

        // 2. Non-cwd harness (e.g. Antigravity) pins its first-observed project per session_id.
        let cache_file = base.join("session-projects.json");
        let agy_session = DetectedSession {
            harness: Some(HarnessKind::Agy),
            session_id: Some("c658f340-test".to_string()),
            title: Some("My Session".to_string()),
            cwd: None,
        };
        assert_eq!(
            resolve_stable_project(&agy_session, &root_game, Some(&cache_file)),
            "game"
        );
        // Even after cd'ing into another directory, the same session keeps "game".
        assert_eq!(
            resolve_stable_project(&agy_session, &other_repo, Some(&cache_file)),
            "game"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn stable_peer_remembers_same_harness_override_per_session() {
        let base = std::env::temp_dir().join(format!(
            "voxloop-stable-peer-same-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let cache_file = base.join("session-peers.json");

        let opencode_session = DetectedSession {
            harness: Some(HarnessKind::Opencode),
            session_id: Some("ses_d1234567".to_string()),
            title: None,
            cwd: None,
        };

        // First call with explicit --peer caches it.
        let first_peer = resolve_stable_peer(
            &opencode_session,
            Some("opencode-custom"),
            None,
            Some(&cache_file),
        );
        assert_eq!(first_peer.as_deref(), Some("opencode-custom"));

        // Subsequent call in the same session without --peer reuses the cached peer.
        let second_peer =
            resolve_stable_peer(&opencode_session, None, None, Some(&cache_file));
        assert_eq!(second_peer.as_deref(), Some("opencode-custom"));

        let ctx = build_agent_context(
            opencode_session,
            "my-repo".to_string(),
            "devbox".to_string(),
            ContextOverrides {
                peer: second_peer.as_deref(),
                project: None,
                voice: None,
            },
        );
        assert_eq!(ctx.agent_peer, "opencode-custom");
        assert_eq!(ctx.harness, HarnessKind::Opencode);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn stable_peer_cross_harness_guard_prevents_parent_cache_pollution() {
        let base = std::env::temp_dir().join(format!(
            "voxloop-stable-peer-cross-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let cache_file = base.join("session-peers.json");

        let agy_session = DetectedSession {
            harness: Some(HarnessKind::Agy),
            session_id: Some("c658f340-test".to_string()),
            title: Some("Parent Session".to_string()),
            cwd: None,
        };

        // Calling with another harness's prefix still uses it for this call,
        // but must NOT persist it under the Agy session key.
        let explicit = resolve_stable_peer(
            &agy_session,
            Some("opencode-custom"),
            None,
            Some(&cache_file),
        );
        assert_eq!(explicit.as_deref(), Some("opencode-custom"));
        assert!(!cache_file.exists());

        // Subsequent Agy call without --peer still derives its own agy-... peer.
        let fallback = resolve_stable_peer(&agy_session, None, None, Some(&cache_file));
        assert!(fallback.is_none());

        // Even if the cache file somehow contains a mismatched-harness peer, reads ignore it.
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(
            &cache_file,
            r#"{"agy:c658f340-test":"opencode-polluted"}"#,
        )
        .unwrap();
        assert!(resolve_stable_peer(&agy_session, None, None, Some(&cache_file)).is_none());

        let ctx = build_agent_context(
            agy_session,
            "my-repo".to_string(),
            "devbox".to_string(),
            ContextOverrides {
                peer: fallback.as_deref(),
                project: None,
                voice: None,
            },
        );
        assert_eq!(ctx.agent_peer, "agy-my-repo-c658");
        assert_eq!(ctx.harness, HarnessKind::Agy);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn stable_peer_explicit_override_and_env_update_cache() {
        let base = std::env::temp_dir().join(format!(
            "voxloop-stable-peer-update-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let cache_file = base.join("session-peers.json");

        let opencode_session = DetectedSession {
            harness: Some(HarnessKind::Opencode),
            session_id: Some("ses_update99".to_string()),
            title: None,
            cwd: None,
        };

        // VOXLOOP_PEER env populates the cache when no --peer flag is given.
        assert_eq!(
            resolve_stable_peer(
                &opencode_session,
                None,
                Some("opencode-alpha"),
                Some(&cache_file),
            )
            .as_deref(),
            Some("opencode-alpha")
        );
        assert_eq!(
            resolve_stable_peer(&opencode_session, None, None, Some(&cache_file)).as_deref(),
            Some("opencode-alpha")
        );

        // Explicit --peer beats env and overwrites the cached value.
        assert_eq!(
            resolve_stable_peer(
                &opencode_session,
                Some("opencode-beta"),
                Some("opencode-alpha"),
                Some(&cache_file),
            )
            .as_deref(),
            Some("opencode-beta")
        );
        assert_eq!(
            resolve_stable_peer(&opencode_session, None, None, Some(&cache_file)).as_deref(),
            Some("opencode-beta")
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn stable_peer_without_session_id_never_reads_or_writes_cache() {
        let base = std::env::temp_dir().join(format!(
            "voxloop-stable-peer-nosid-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let cache_file = base.join("session-peers.json");

        let no_sid_session = DetectedSession {
            harness: Some(HarnessKind::Opencode),
            session_id: None,
            title: None,
            cwd: None,
        };

        assert_eq!(
            resolve_stable_peer(
                &no_sid_session,
                Some("opencode-custom"),
                None,
                Some(&cache_file),
            )
            .as_deref(),
            Some("opencode-custom")
        );
        assert!(!cache_file.exists());

        // Even if a cache file exists, a session without session_id never reads from it.
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(&cache_file, r#"{"opencode:":"opencode-custom"}"#).unwrap();
        assert!(resolve_stable_peer(&no_sid_session, None, None, Some(&cache_file)).is_none());

        let _ = std::fs::remove_dir_all(&base);
    }
}
