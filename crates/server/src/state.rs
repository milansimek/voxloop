use crate::config::ServerConfig;
use crate::push::{PushError, WebPushManager};
use crate::speaker::SpeakerVerifier;
use crate::store::{Store, StoreError};
use crate::stt::parakeet::ParakeetOrtEngine;
use crate::tts::{TtsError, TtsProvider, build_tts_provider};
use chrono::{DateTime, Utc};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::sync::broadcast;
use voxloop_core::{DeviceInfo, RoutableSession, StreamEvent};

const EVENT_CHANNEL_CAPACITY: usize = 256;
const DISPATCH_CHANNEL_CAPACITY: usize = 256;
const AGENT_BUS_CACHE_TTL: Duration = Duration::from_secs(4);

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
    pub agent_bus_cache: Arc<tokio::sync::Mutex<Option<(Instant, Vec<RoutableSession>)>>>,
    pub enable_agent_bus: bool,
    pub tts: Option<Arc<dyn TtsProvider>>,
    pub stt: Arc<ParakeetOrtEngine>,
    pub speaker: Arc<SpeakerVerifier>,
    pub push: WebPushManager,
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
        let stt = Arc::new(ParakeetOrtEngine::new(config.parakeet_dir()));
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
        stt: Arc<ParakeetOrtEngine>,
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
}
