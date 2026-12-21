use crate::config::ServerConfig;
use crate::push::{PushError, WebPushManager};
use crate::speaker::SpeakerVerifier;
use crate::store::{Store, StoreError};
use crate::stt::SttService;
use crate::tts::{TtsError, TtsProvider, build_tts_provider};
use chrono::{DateTime, Utc};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::sync::{broadcast, oneshot};
use voxloop_core::{DeviceInfo, OpenUrlEvent, RoutableSession, StreamEvent, WindowActionResult};

const EVENT_CHANNEL_CAPACITY: usize = 256;
const DISPATCH_CHANNEL_CAPACITY: usize = 256;
const AGENT_BUS_CACHE_TTL: Duration = Duration::from_secs(4);
pub const PENDING_OPEN_URL_TTL_SECS: i64 = 120;
pub const MAX_PENDING_OPEN_URLS_PER_DEVICE: usize = 8;

#[derive(Debug, Error)]
pub enum StateInitError {
    #[error("store initialization failed: {0}")]
    Store(#[from] StoreError),
    #[error("web push initialization failed: {0}")]
    Push(#[from] PushError),
    #[error("TTS initialization failed: {0}")]
    Tts(#[from] TtsError),
}

#[derive(Debug, Default)]
pub struct DeviceActivity {
    pub last_active_device: Option<String>,
    pub connected_devices: HashMap<String, usize>,
    pub device_last_seen: HashMap<String, DateTime<Utc>>,
}

pub struct DeviceStreamGuard {
    device_id: String,
    activity: Arc<RwLock<DeviceActivity>>,
}

impl Drop for DeviceStreamGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.activity.write() {
            if let Some(count) = guard.connected_devices.get_mut(&self.device_id) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    guard.connected_devices.remove(&self.device_id);
                }
            }
        }
    }
}

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<ServerConfig>,
    pub store: Store,
    pub events_tx: broadcast::Sender<StreamEvent>,
    pub dispatch_tx: broadcast::Sender<String>,
    pub active_session_waiters: Arc<Mutex<HashMap<String, usize>>>,
    pub device_activity: Arc<RwLock<DeviceActivity>>,
    pub pending_open_urls: Arc<Mutex<HashMap<String, Vec<OpenUrlEvent>>>>,
    pub pending_window_actions: Arc<Mutex<HashMap<String, oneshot::Sender<WindowActionResult>>>>,
    pub agent_bus_cache: Arc<tokio::sync::Mutex<Option<(Instant, Vec<RoutableSession>)>>>,
    pub enable_agent_bus: bool,
    pub tts: Option<Arc<dyn TtsProvider>>,
    pub stt: Arc<SttService>,
    pub speaker: Arc<SpeakerVerifier>,
    pub push: WebPushManager,
}

pub struct PendingWindowActionGuard {
    id: String,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<WindowActionResult>>>>,
}

impl Drop for PendingWindowActionGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.pending.lock() {
            map.remove(&self.id);
        }
    }
}

pub struct SessionWaiterGuard {
    peer: String,
    waiters: Arc<Mutex<HashMap<String, usize>>>,
    store: Store,
}

impl Drop for SessionWaiterGuard {
    fn drop(&mut self) {
        let remaining = {
            let mut map = self
                .waiters
                .lock()
                .expect("active_session_waiters mutex poisoned");
            if let Some(count) = map.get_mut(&self.peer) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    map.remove(&self.peer);
                    0
                } else {
                    *count
                }
            } else {
                0
            }
        };
        if remaining == 0 {
            let _ = self.store.set_session_listening(&self.peer, false);
        }
    }
}

impl AppState {
    pub fn from_config(config: ServerConfig) -> Result<Self, StateInitError> {
        let store = Store::open(&config.db_path(), &config.audio_dir())?;
        let tts = build_tts_provider(&config)?;
        let stt = Arc::new(SttService::new(&config));
        let speaker = Arc::new(SpeakerVerifier::new(config.data_dir.clone()));
        let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone())?;
        let (events_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        let (dispatch_tx, _) = broadcast::channel(DISPATCH_CHANNEL_CAPACITY);

        Ok(Self {
            config: Arc::new(config),
            store,
            events_tx,
            dispatch_tx,
            active_session_waiters: Arc::new(Mutex::new(HashMap::new())),
            device_activity: Arc::new(RwLock::new(DeviceActivity::default())),
            pending_open_urls: Arc::new(Mutex::new(HashMap::new())),
            pending_window_actions: Arc::new(Mutex::new(HashMap::new())),
            agent_bus_cache: Arc::new(tokio::sync::Mutex::new(None)),
            enable_agent_bus: true,
            tts,
            stt,
            speaker,
            push,
        })
    }

    pub fn with_components(
        config: ServerConfig,
        store: Store,
        tts: Option<Arc<dyn TtsProvider>>,
        stt: Arc<SttService>,
        push: WebPushManager,
    ) -> Self {
        let (events_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        let (dispatch_tx, _) = broadcast::channel(DISPATCH_CHANNEL_CAPACITY);
        let speaker = Arc::new(SpeakerVerifier::new(config.data_dir.clone()));
        Self {
            config: Arc::new(config),
            store,
            events_tx,
            dispatch_tx,
            active_session_waiters: Arc::new(Mutex::new(HashMap::new())),
            device_activity: Arc::new(RwLock::new(DeviceActivity::default())),
            pending_open_urls: Arc::new(Mutex::new(HashMap::new())),
            pending_window_actions: Arc::new(Mutex::new(HashMap::new())),
            agent_bus_cache: Arc::new(tokio::sync::Mutex::new(None)),
            enable_agent_bus: true,
            tts,
            stt,
            speaker,
            push,
        }
    }

    pub fn with_agent_bus_enabled(mut self, enabled: bool) -> Self {
        self.enable_agent_bus = enabled;
        self
    }

    /// Return live `agent-bus` sessions with a 4-second in-memory TTL cache so back-to-back
    /// `/dispatch/match`, `/dispatch/send`, and `/sessions` requests share one `agent-bus list`
    /// call unless `force_refresh` is explicitly requested.
    pub async fn cached_agent_bus_sessions(&self, force_refresh: bool) -> Vec<RoutableSession> {
        if !self.enable_agent_bus {
            return Vec::new();
        }
        let mut guard = self.agent_bus_cache.lock().await;
        if !force_refresh
            && let Some((fetched_at, ref sessions)) = *guard
            && fetched_at.elapsed() < AGENT_BUS_CACHE_TTL
        {
            return sessions.clone();
        }
        let fresh = crate::agent_bus::list_agent_bus_sessions().await;
        *guard = Some((Instant::now(), fresh.clone()));
        fresh
    }

    pub fn broadcast(&self, event: StreamEvent) {
        let _ = self.events_tx.send(event);
    }

    pub fn notify_dispatch(&self, peer: &str) {
        let _ = self.dispatch_tx.send(peer.to_string());
    }

    pub fn acquire_session_waiter(&self, peer: &str) -> Result<SessionWaiterGuard, StoreError> {
        let peer = peer.trim().to_string();
        {
            let mut map = self
                .active_session_waiters
                .lock()
                .expect("active_session_waiters mutex poisoned");
            *map.entry(peer.clone()).or_insert(0) += 1;
        }
        if let Err(err) = self.store.set_session_listening(&peer, true) {
            let mut map = self
                .active_session_waiters
                .lock()
                .expect("active_session_waiters mutex poisoned");
            if let Some(count) = map.get_mut(&peer) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    map.remove(&peer);
                }
            }
            return Err(err);
        }
        Ok(SessionWaiterGuard {
            peer,
            waiters: Arc::clone(&self.active_session_waiters),
            store: self.store.clone(),
        })
    }

    pub fn is_session_listening(&self, peer: &str) -> bool {
        let peer = peer.trim();
        let map = self
            .active_session_waiters
            .lock()
            .expect("active_session_waiters mutex poisoned");
        map.get(peer).copied().unwrap_or(0) > 0
    }

    pub fn record_device_activity(&self, device_id: &str) {
        let trimmed = device_id.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.device_activity.write() {
            guard.last_active_device = Some(trimmed.to_string());
            guard.device_last_seen.insert(trimmed.to_string(), Utc::now());
        }
    }

    pub fn record_device_seen(&self, device_id: &str) {
        let trimmed = device_id.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.device_activity.write() {
            guard.device_last_seen.insert(trimmed.to_string(), Utc::now());
            if guard.last_active_device.is_none() {
                guard.last_active_device = Some(trimmed.to_string());
            }
        }
    }

    pub fn acquire_device_stream(&self, device_id: &str) -> Option<DeviceStreamGuard> {
        let trimmed = device_id.trim();
        if trimmed.is_empty() {
            return None;
        }
        let id = trimmed.to_string();
        if let Ok(mut guard) = self.device_activity.write() {
            *guard.connected_devices.entry(id.clone()).or_insert(0) += 1;
            guard.device_last_seen.insert(id.clone(), Utc::now());
            if guard.last_active_device.is_none() {
                guard.last_active_device = Some(id.clone());
            }
        }
        Some(DeviceStreamGuard {
            device_id: id,
            activity: Arc::clone(&self.device_activity),
        })
    }

    pub fn is_device_connected(&self, device_id: &str) -> bool {
        let trimmed = device_id.trim();
        if trimmed.is_empty() {
            return false;
        }
        self.device_activity
            .read()
            .ok()
            .is_some_and(|guard| guard.connected_devices.get(trimmed).copied().unwrap_or(0) > 0)
    }

    pub fn online_device_ids(&self) -> HashSet<String> {
        self.device_activity
            .read()
            .ok()
            .map(|guard| {
                guard
                    .connected_devices
                    .iter()
                    .filter(|(_, count)| **count > 0)
                    .map(|(id, _)| id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn hydrate_and_sort_devices(&self, mut devices: Vec<DeviceInfo>) -> Vec<DeviceInfo> {
        let online = self.online_device_ids();
        for device in &mut devices {
            device.online = online.contains(device.device_id.trim());
        }
        devices.sort_by(|a, b| {
            b.online
                .cmp(&a.online)
                .then_with(|| b.is_active_speaker.cmp(&a.is_active_speaker))
                .then_with(|| b.last_seen_at.cmp(&a.last_seen_at))
                .then_with(|| a.device_id.cmp(&b.device_id))
        });
        devices
    }

    pub fn last_active_device(&self) -> Option<String> {
        self.device_activity
            .read()
            .ok()
            .and_then(|guard| guard.last_active_device.clone())
    }

    pub fn connected_devices_by_recency(&self) -> Vec<(String, DateTime<Utc>)> {
        let Ok(guard) = self.device_activity.read() else {
            return Vec::new();
        };
        let mut out: Vec<(String, DateTime<Utc>)> = guard
            .connected_devices
            .iter()
            .filter(|(_, count)| **count > 0)
            .map(|(id, _)| {
                let seen = guard
                    .device_last_seen
                    .get(id)
                    .copied()
                    .unwrap_or_else(Utc::now);
                (id.clone(), seen)
            })
            .collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        out
    }

    pub fn device_last_seen_map(&self) -> HashMap<String, DateTime<Utc>> {
        self.device_activity
            .read()
            .ok()
            .map(|guard| guard.device_last_seen.clone())
            .unwrap_or_default()
    }

    pub fn enqueue_pending_open_url(&self, event: OpenUrlEvent) {
        self.enqueue_pending_open_url_at(event, Utc::now());
    }

    pub fn enqueue_pending_open_url_at(&self, event: OpenUrlEvent, now: DateTime<Utc>) {
        let device_id = event.target_device.trim();
        if device_id.is_empty() {
            return;
        }
        let cutoff = now - chrono::Duration::seconds(PENDING_OPEN_URL_TTL_SECS);
        let Ok(mut map) = self.pending_open_urls.lock() else {
            return;
        };

        map.retain(|_, list| {
            list.retain(|existing| existing.created_at >= cutoff);
            !list.is_empty()
        });

        if event.created_at < cutoff {
            return;
        }

        let queue = map.entry(device_id.to_string()).or_default();
        queue.retain(|existing| existing.url != event.url);
        queue.push(event);
        if queue.len() > MAX_PENDING_OPEN_URLS_PER_DEVICE {
            let excess = queue.len() - MAX_PENDING_OPEN_URLS_PER_DEVICE;
            queue.drain(..excess);
        }
    }

    pub fn drain_pending_open_urls(&self, device_id: &str) -> Vec<OpenUrlEvent> {
        self.drain_pending_open_urls_at(device_id, Utc::now())
    }

    pub fn drain_pending_open_urls_at(
        &self,
        device_id: &str,
        now: DateTime<Utc>,
    ) -> Vec<OpenUrlEvent> {
        let trimmed = device_id.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let cutoff = now - chrono::Duration::seconds(PENDING_OPEN_URL_TTL_SECS);
        let Ok(mut map) = self.pending_open_urls.lock() else {
            return Vec::new();
        };
        let Some(mut events) = map.remove(trimmed) else {
            return Vec::new();
        };
        events.retain(|ev| ev.created_at >= cutoff);
        events
    }

    pub fn register_pending_window_action(
        &self,
        id: &str,
    ) -> (oneshot::Receiver<WindowActionResult>, PendingWindowActionGuard) {
        let (tx, rx) = oneshot::channel();
        let key = id.to_string();
        if let Ok(mut map) = self.pending_window_actions.lock() {
            map.insert(key.clone(), tx);
        }
        let guard = PendingWindowActionGuard {
            id: key,
            pending: Arc::clone(&self.pending_window_actions),
        };
        (rx, guard)
    }

    pub fn complete_pending_window_action(&self, result: WindowActionResult) -> bool {
        let sender = self
            .pending_window_actions
            .lock()
            .ok()
            .and_then(|mut map| map.remove(result.id.trim()));
        if let Some(tx) = sender {
            let _ = tx.send(result);
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TtsProviderKind;
    use tempfile::TempDir;

    fn test_state(tmp: &TempDir) -> AppState {
        let config = ServerConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            data_dir: tmp.path().to_path_buf(),
            web_dir: None,
            voice_previews_dir: None,
            token: None,
            tts_provider: TtsProviderKind::None,
            default_voice: None,
            intro_voice: None,
            lead_in_ms: 0,
            default_preview_secs: 5,
            vapid_subject: "mailto:test@example.com".to_string(),
            dispatch_llm_url: None,
            dispatch_llm_model: None,
            dispatch_llm_api_key: None,
            dispatch_llm_timeout_ms: 1500,
            stt_base_url: None,
            stt_api_key: None,
            stt_model: "whisper-large-v3-turbo".to_string(),
            stt_timeout_secs: 15,
        };
        AppState::from_config(config)
            .unwrap()
            .with_agent_bus_enabled(false)
    }

    fn sample_open_event(
        id: &str,
        device: &str,
        url: &str,
        created_at: DateTime<Utc>,
    ) -> OpenUrlEvent {
        OpenUrlEvent {
            id: id.to_string(),
            url: url.to_string(),
            label: Some(format!("Label {id}")),
            from_peer: Some("agent-test".to_string()),
            target_device: device.to_string(),
            created_at,
        }
    }

    #[test]
    fn open_url_pending_queue_prunes_expired_and_drains_fifo() {
        let tmp = TempDir::new().unwrap();
        let state = test_state(&tmp);
        let t0 = Utc::now();

        let expired = sample_open_event("old", "linux-desk1", "https://example.com/old", t0);
        let fresh1 = sample_open_event(
            "fresh1",
            "linux-desk1",
            "https://example.com/1",
            t0 + chrono::Duration::seconds(30),
        );
        let fresh2 = sample_open_event(
            "fresh2",
            "linux-desk1",
            "https://example.com/2",
            t0 + chrono::Duration::seconds(60),
        );
        let other_dev = sample_open_event(
            "other",
            "windows-laptop1",
            "https://example.com/other",
            t0 + chrono::Duration::seconds(60),
        );

        state.enqueue_pending_open_url_at(expired, t0);
        state.enqueue_pending_open_url_at(fresh1.clone(), t0 + chrono::Duration::seconds(30));
        state.enqueue_pending_open_url_at(fresh2.clone(), t0 + chrono::Duration::seconds(60));
        state.enqueue_pending_open_url_at(other_dev.clone(), t0 + chrono::Duration::seconds(60));

        // At t0 + 125s, `old` is 125s old (> 120s TTL) while fresh1 (95s) and fresh2 (65s) remain.
        let drain_time = t0 + chrono::Duration::seconds(PENDING_OPEN_URL_TTL_SECS + 5);
        let drained = state.drain_pending_open_urls_at("linux-desk1", drain_time);
        assert_eq!(drained, vec![fresh1, fresh2]);

        // Draining removes the device entry from the map, so a second drain is empty and map cleaned up.
        assert!(
            state
                .drain_pending_open_urls_at("linux-desk1", drain_time)
                .is_empty()
        );
        assert!(
            !state
                .pending_open_urls
                .lock()
                .unwrap()
                .contains_key("linux-desk1")
        );

        // Other device's queued event is unaffected.
        let other_drained = state.drain_pending_open_urls_at("windows-laptop1", drain_time);
        assert_eq!(other_drained, vec![other_dev]);
        assert!(state.pending_open_urls.lock().unwrap().is_empty());
    }

    #[test]
    fn open_url_pending_queue_deduplicates_exact_url_per_device() {
        let tmp = TempDir::new().unwrap();
        let state = test_state(&tmp);
        let t0 = Utc::now();

        let first = sample_open_event("id-1", "linux-desk1", "https://example.com/a", t0);
        let second = sample_open_event(
            "id-2",
            "linux-desk1",
            "https://example.com/b",
            t0 + chrono::Duration::seconds(5),
        );
        let retry_a = sample_open_event(
            "id-3",
            "linux-desk1",
            "https://example.com/a",
            t0 + chrono::Duration::seconds(10),
        );
        let same_url_other_device = sample_open_event(
            "id-4",
            "windows-laptop1",
            "https://example.com/a",
            t0 + chrono::Duration::seconds(10),
        );

        state.enqueue_pending_open_url_at(first, t0);
        state.enqueue_pending_open_url_at(second.clone(), t0 + chrono::Duration::seconds(5));
        state.enqueue_pending_open_url_at(retry_a.clone(), t0 + chrono::Duration::seconds(10));
        state.enqueue_pending_open_url_at(
            same_url_other_device.clone(),
            t0 + chrono::Duration::seconds(10),
        );

        let drained =
            state.drain_pending_open_urls_at("linux-desk1", t0 + chrono::Duration::seconds(15));
        assert_eq!(drained, vec![second, retry_a]);

        let other =
            state.drain_pending_open_urls_at("windows-laptop1", t0 + chrono::Duration::seconds(15));
        assert_eq!(other, vec![same_url_other_device]);
    }

    #[test]
    fn open_url_pending_queue_caps_at_max_per_device_dropping_oldest() {
        let tmp = TempDir::new().unwrap();
        let state = test_state(&tmp);
        let t0 = Utc::now();

        for i in 0..(MAX_PENDING_OPEN_URLS_PER_DEVICE + 3) {
            let ts = t0 + chrono::Duration::seconds(i as i64);
            let ev = sample_open_event(
                &format!("id-{i}"),
                "linux-desk1",
                &format!("https://example.com/{i}"),
                ts,
            );
            state.enqueue_pending_open_url_at(ev, ts);
        }

        let drained =
            state.drain_pending_open_urls_at("linux-desk1", t0 + chrono::Duration::seconds(20));
        assert_eq!(drained.len(), MAX_PENDING_OPEN_URLS_PER_DEVICE);
        let urls: Vec<&str> = drained.iter().map(|ev| ev.url.as_str()).collect();
        let expected: Vec<String> = (3..(MAX_PENDING_OPEN_URLS_PER_DEVICE + 3))
            .map(|i| format!("https://example.com/{i}"))
            .collect();
        assert_eq!(urls, expected.iter().map(String::as_str).collect::<Vec<_>>());
    }
}
