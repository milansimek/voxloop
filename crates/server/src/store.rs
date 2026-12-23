use crate::speaker::{average_embeddings, l2_normalize};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use thiserror::Error;
use voxloop_core::{
    API_PREFIX, AttachmentRef, DEFAULT_PREFERRED_VOICE_PROVIDER, DEFAULT_SPEAKER_THRESHOLD,
    DeviceInfo, DictionaryConfig, HarnessKind, InboundDispatch, MAX_MESSAGE_ATTACHMENTS,
    MAX_SPEAKER_THRESHOLD, MIN_SPEAKER_THRESHOLD, MessageLink, MessageMode, MessageStatus,
    RegisterSessionRequest, ReplyVia, RoutableSession, SentDispatchItem, SessionSource,
    SpeakerProfileStatus, UpdateSpeakerSettingsRequest, VoiceMessage, is_valid_attachment_id,
    new_dispatch_id, normalize_preferred_voice_provider,
};

pub const DEFAULT_AUDIO_CACHE_MAX_BYTES: u64 = 250 * 1024 * 1024;
pub const SPEAKER_PROFILE_SETTING_KEY: &str = "speaker_profile";
pub const STT_DICTIONARY_SETTING_KEY: &str = "stt_dictionary";
pub const PREFERRED_VOICE_PROVIDER_SETTING_KEY: &str = "preferred_voice_provider";
pub const MAX_SPEAKER_SAMPLES: usize = 20;

fn default_speaker_threshold() -> f32 {
    DEFAULT_SPEAKER_THRESHOLD
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredSpeakerProfile {
    #[serde(default)]
    pub samples: Vec<Vec<f32>>,
    #[serde(default)]
    pub centroid: Option<Vec<f32>>,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_speaker_threshold")]
    pub threshold: f32,
    #[serde(default)]
    pub apply_to_ptt: bool,
    #[serde(default)]
    pub updated_at: Option<DateTime<Utc>>,
}

impl Default for StoredSpeakerProfile {
    fn default() -> Self {
        Self {
            samples: Vec::new(),
            centroid: None,
            enabled: false,
            threshold: DEFAULT_SPEAKER_THRESHOLD,
            apply_to_ptt: false,
            updated_at: None,
        }
    }
}

impl StoredSpeakerProfile {
    pub fn to_status(&self, model_ready: bool) -> SpeakerProfileStatus {
        SpeakerProfileStatus {
            model_ready,
            enrolled: self.centroid.is_some() && !self.samples.is_empty(),
            sample_count: self.samples.len(),
            enabled: self.enabled,
            threshold: self.threshold,
            apply_to_ptt: self.apply_to_ptt,
            updated_at: self.updated_at,
        }
    }

    fn normalize(&mut self) {
        if !self.threshold.is_finite() {
            self.threshold = DEFAULT_SPEAKER_THRESHOLD;
        } else {
            self.threshold = self
                .threshold
                .clamp(MIN_SPEAKER_THRESHOLD, MAX_SPEAKER_THRESHOLD);
        }
    }
}

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("invalid data in store: {0}")]
    InvalidData(String),
    #[error("not found: {0}")]
    NotFound(String),
}

#[derive(Debug, Clone)]
pub struct CachedAudio {
    pub hash: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone)]
pub struct StoredPushSubscription {
    pub device_id: String,
    pub endpoint: String,
    pub p256dh: String,
    pub auth_secret: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredAttachment {
    pub id: String,
    pub ext: String,
    pub mime: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bytes: u64,
    pub filename: Option<String>,
    pub created_at: i64,
}

impl StoredAttachment {
    pub fn to_ref(&self) -> AttachmentRef {
        AttachmentRef {
            id: self.id.clone(),
            url: format!("{API_PREFIX}/attachments/{}", self.id),
            mime: self.mime.clone(),
            width: self.width,
            height: self.height,
            bytes: self.bytes,
            filename: self.filename.clone(),
            local_path: None,
        }
    }
}

#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
    audio_dir: PathBuf,
    max_audio_cache_bytes: u64,
}

impl Store {
    pub fn open(db_path: &Path, audio_dir: &Path) -> Result<Self, StoreError> {
        Self::open_with_cache_limit(db_path, audio_dir, DEFAULT_AUDIO_CACHE_MAX_BYTES)
    }

    pub fn open_with_cache_limit(
        db_path: &Path,
        audio_dir: &Path,
        max_audio_cache_bytes: u64,
    ) -> Result<Self, StoreError> {
        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::create_dir_all(audio_dir)?;

        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 5000;
            ",
        )?;

        init_schema(&conn)?;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            audio_dir: audio_dir.to_path_buf(),
            max_audio_cache_bytes,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().expect("sqlite connection mutex poisoned")
    }

    pub fn insert_message(&self, msg: &VoiceMessage) -> Result<(), StoreError> {
        let conn = self.lock();
        let choices_json = serde_json::to_string(&msg.choices)?;
        let links_json = serde_json::to_string(&msg.links)?;
        let attachments_json = serde_json::to_string(&msg.attachments)?;
        let reply_attachments_json = serde_json::to_string(&msg.reply_attachments)?;
        conn.execute(
            "INSERT INTO messages (
                id, mode, status, agent_peer, harness, host, project,
                session_title, spoken_text, lang, voice_id, choices_json,
                audio_hash, audio_url, duration_ms, intro_audio_url, intro_duration_ms,
                reply_text, reply_via, created_at, replied_at, links_json, sender_nickname,
                reply_attachments_json, attachments_json
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                ?8, ?9, ?10, ?11, ?12,
                ?13, ?14, ?15, ?16, ?17,
                ?18, ?19, ?20, ?21, ?22, ?23,
                ?24, ?25
            )",
            params![
                msg.id,
                msg.mode.as_str(),
                msg.status.as_str(),
                msg.agent_peer,
                msg.harness.as_str(),
                msg.host,
                msg.project,
                msg.session_title,
                msg.spoken_text,
                msg.lang,
                msg.voice_id,
                choices_json,
                msg.audio_hash,
                msg.audio_url,
                msg.duration_ms.map(|v| v as i64),
                msg.intro_audio_url,
                msg.intro_duration_ms.map(|v| v as i64),
                msg.reply_text,
                msg.reply_via.map(|v| v.as_str()),
                msg.created_at.to_rfc3339(),
                msg.replied_at.map(|dt| dt.to_rfc3339()),
                links_json,
                msg.sender_nickname,
                reply_attachments_json,
                attachments_json,
            ],
        )?;
        Ok(())
    }

    pub fn set_message_audio(
        &self,
        id: &str,
        audio_hash: &str,
        audio_url: &str,
        duration_ms: u64,
    ) -> Result<(), StoreError> {
        let conn = self.lock();
        let updated = conn.execute(
            "UPDATE messages
             SET audio_hash = ?1, audio_url = ?2, duration_ms = ?3
             WHERE id = ?4",
            params![audio_hash, audio_url, duration_ms as i64, id],
        )?;
        if updated == 0 {
            return Err(StoreError::NotFound(format!("message {id}")));
        }
        Ok(())
    }

    pub fn get_message(&self, id: &str) -> Result<Option<VoiceMessage>, StoreError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT
                id, mode, status, agent_peer, harness, host, project,
                session_title, spoken_text, lang, voice_id, choices_json,
                audio_hash, audio_url, duration_ms, intro_audio_url, intro_duration_ms,
                reply_text, reply_via, created_at, replied_at, links_json, sender_nickname,
                reply_attachments_json, attachments_json
             FROM messages WHERE id = ?1",
        )?;
        let row = stmt.query_row(params![id], row_to_message).optional()?;
        match row {
            Some(res) => Ok(Some(res?)),
            None => Ok(None),
        }
    }

    pub fn list_messages(
        &self,
        status: Option<MessageStatus>,
        limit: usize,
    ) -> Result<Vec<VoiceMessage>, StoreError> {
        let conn = self.lock();
        let limit_i64 = limit.clamp(1, 500) as i64;
        let mut out = Vec::new();
        if let Some(st) = status {
            let mut stmt = conn.prepare(
                "SELECT
                    id, mode, status, agent_peer, harness, host, project,
                    session_title, spoken_text, lang, voice_id, choices_json,
                    audio_hash, audio_url, duration_ms, intro_audio_url, intro_duration_ms,
                    reply_text, reply_via, created_at, replied_at, links_json, sender_nickname,
                    reply_attachments_json, attachments_json
                 FROM messages
                 WHERE status = ?1
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![st.as_str(), limit_i64], row_to_message)?;
            for r in rows {
                out.push(r??);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT
                    id, mode, status, agent_peer, harness, host, project,
                    session_title, spoken_text, lang, voice_id, choices_json,
                    audio_hash, audio_url, duration_ms, intro_audio_url, intro_duration_ms,
                    reply_text, reply_via, created_at, replied_at, links_json, sender_nickname,
                    reply_attachments_json, attachments_json
                 FROM messages
                 ORDER BY CASE WHEN status = 'waiting' THEN 0 ELSE 1 END, created_at DESC, id DESC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![limit_i64], row_to_message)?;
            for r in rows {
                out.push(r??);
            }
        }
        Ok(out)
    }

    pub fn mark_replied(
        &self,
        id: &str,
        reply_text: &str,
        via: ReplyVia,
        reply_attachments: &[AttachmentRef],
    ) -> Result<VoiceMessage, StoreError> {
        let now = Utc::now();
        let reply_attachments_json = serde_json::to_string(reply_attachments)?;
        {
            let conn = self.lock();
            let updated = conn.execute(
                "UPDATE messages
                 SET status = ?1, reply_text = ?2, reply_via = ?3, replied_at = ?4, reply_attachments_json = ?5
                 WHERE id = ?6",
                params![
                    MessageStatus::Replied.as_str(),
                    reply_text,
                    via.as_str(),
                    now.to_rfc3339(),
                    reply_attachments_json,
                    id
                ],
            )?;
            if updated == 0 {
                return Err(StoreError::NotFound(format!("message {id}")));
            }
        }
        self.get_message(id)?
            .ok_or_else(|| StoreError::NotFound(format!("message {id}")))
    }

    pub fn mark_dismissed(&self, id: &str) -> Result<VoiceMessage, StoreError> {
        let now = Utc::now();
        {
            let conn = self.lock();
            let updated = conn.execute(
                "UPDATE messages
                 SET status = ?1, replied_at = COALESCE(replied_at, ?2)
                 WHERE id = ?3",
                params![MessageStatus::Dismissed.as_str(), now.to_rfc3339(), id],
            )?;
            if updated == 0 {
                return Err(StoreError::NotFound(format!("message {id}")));
            }
        }
        self.get_message(id)?
            .ok_or_else(|| StoreError::NotFound(format!("message {id}")))
    }

    pub fn mark_all_read(&self) -> Result<usize, StoreError> {
        let now = Utc::now().to_rfc3339();
        let conn = self.lock();
        let updated = conn.execute(
            "UPDATE messages
             SET status = ?1, replied_at = COALESCE(replied_at, ?2)
             WHERE status = ?3",
            params![
                MessageStatus::Dismissed.as_str(),
                now,
                MessageStatus::Waiting.as_str()
            ],
        )?;
        Ok(updated)
    }

    pub fn count_waiting(&self) -> Result<usize, StoreError> {
        let conn = self.lock();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE status = ?1",
            params![MessageStatus::Waiting.as_str()],
            |row| row.get(0),
        )?;
        Ok(count.max(0) as usize)
    }

    pub fn latest_voices_by_peer(&self) -> Result<HashMap<String, String>, StoreError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT agent_peer, voice_id
             FROM (
                 SELECT
                     agent_peer,
                     voice_id,
                     ROW_NUMBER() OVER (PARTITION BY agent_peer ORDER BY created_at DESC, id DESC) AS rn
                 FROM messages
                 WHERE TRIM(voice_id) != ''
             )
             WHERE rn = 1",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = HashMap::new();
        for row in rows {
            let (peer, voice_id) = row?;
            let peer = peer.trim().to_string();
            let voice_id = voice_id.trim().to_string();
            if !peer.is_empty() && !voice_id.is_empty() {
                out.insert(peer, voice_id);
            }
        }
        Ok(out)
    }

    pub fn latest_interactions_by_peer(&self) -> Result<HashMap<String, DateTime<Utc>>, StoreError> {
        let conn = self.lock();
        let mut out: HashMap<String, DateTime<Utc>> = HashMap::new();

        let record_max = |map: &mut HashMap<String, DateTime<Utc>>, peer: &str, ts: DateTime<Utc>| {
            let peer = peer.trim();
            if peer.is_empty() {
                return;
            }
            match map.get_mut(peer) {
                Some(existing) => {
                    if ts > *existing {
                        *existing = ts;
                    }
                }
                None => {
                    map.insert(peer.to_string(), ts);
                }
            }
        };

        {
            let mut stmt = conn.prepare(
                "SELECT agent_peer, MAX(created_at), MAX(replied_at)
                 FROM messages
                 WHERE TRIM(agent_peer) != ''
                 GROUP BY agent_peer",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })?;
            for row in rows {
                let (peer, created_at, replied_at) = row?;
                for raw in [created_at, replied_at].into_iter().flatten() {
                    let trimmed = raw.trim();
                    if !trimmed.is_empty()
                        && let Some(dt) = DateTime::parse_from_rfc3339(trimmed)
                            .ok()
                            .map(|dt| dt.with_timezone(&Utc))
                    {
                        record_max(&mut out, &peer, dt);
                    }
                }
            }
        }

        {
            let mut stmt = conn.prepare(
                "SELECT peer, MAX(created_at), MAX(delivered_at)
                 FROM dispatches
                 WHERE TRIM(peer) != ''
                 GROUP BY peer",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                ))
            })?;
            for row in rows {
                let (peer, created_ms, delivered_ms) = row?;
                for ms in [created_ms, delivered_ms].into_iter().flatten() {
                    if let Some(dt) = DateTime::from_timestamp_millis(ms) {
                        record_max(&mut out, &peer, dt);
                    }
                }
            }
        }

        Ok(out)
    }

    pub fn register_device(
        &self,
        device_id: &str,
        label: &str,
        platform: &str,
        app_version: Option<&str>,
        version_code: Option<u32>,
    ) -> Result<DeviceInfo, StoreError> {
        let now = Utc::now();
        let cleaned_version = app_version.map(str::trim).filter(|s| !s.is_empty());
        let version_code_i64 = version_code.map(i64::from);
        let conn = self.lock();
        conn.execute(
            "INSERT INTO devices (
                device_id, label, platform, is_active_speaker, dnd_enabled, last_seen_at,
                app_version, version_code
             )
             VALUES (?1, ?2, ?3, 0, 0, ?4, ?5, ?6)
             ON CONFLICT(device_id) DO UPDATE SET
                label = excluded.label,
                platform = excluded.platform,
                last_seen_at = excluded.last_seen_at,
                app_version = COALESCE(excluded.app_version, devices.app_version),
                version_code = COALESCE(excluded.version_code, devices.version_code)",
            params![
                device_id,
                label,
                platform,
                now.to_rfc3339(),
                cleaned_version,
                version_code_i64,
            ],
        )?;
        let device = conn.query_row(
            "SELECT device_id, label, platform, is_active_speaker, dnd_enabled, last_seen_at,
                    app_version, version_code
             FROM devices WHERE device_id = ?1",
            params![device_id],
            row_to_device,
        )??;
        Ok(device)
    }

    pub fn claim_active_speaker(
        &self,
        device_id: &str,
        label: Option<&str>,
        platform: Option<&str>,
    ) -> Result<Vec<DeviceInfo>, StoreError> {
        let now = Utc::now().to_rfc3339();
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE devices SET is_active_speaker = 0 WHERE is_active_speaker != 0",
            [],
        )?;

        let existing: Option<(String, String)> = tx
            .query_row(
                "SELECT label, platform FROM devices WHERE device_id = ?1",
                params![device_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;

        let resolved_label = label
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| existing.as_ref().map(|(l, _)| l.clone()))
            .unwrap_or_else(|| device_id.to_string());
        let resolved_platform = platform
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| existing.as_ref().map(|(_, p)| p.clone()))
            .unwrap_or_else(|| "unknown".to_string());

        tx.execute(
            "INSERT INTO devices (device_id, label, platform, is_active_speaker, dnd_enabled, last_seen_at)
             VALUES (?1, ?2, ?3, 1, 0, ?4)
             ON CONFLICT(device_id) DO UPDATE SET
                label = excluded.label,
                platform = excluded.platform,
                is_active_speaker = 1,
                last_seen_at = excluded.last_seen_at",
            params![device_id, resolved_label, resolved_platform, now],
        )?;
        tx.commit()?;
        drop(conn);
        self.list_devices()
    }

    pub fn set_device_dnd(&self, device_id: &str, enabled: bool) -> Result<DeviceInfo, StoreError> {
        let now = Utc::now().to_rfc3339();
        let conn = self.lock();
        conn.execute(
            "INSERT INTO devices (device_id, label, platform, is_active_speaker, dnd_enabled, last_seen_at)
             VALUES (?1, ?1, 'unknown', 0, ?2, ?3)
             ON CONFLICT(device_id) DO UPDATE SET
                dnd_enabled = excluded.dnd_enabled,
                last_seen_at = excluded.last_seen_at",
            params![device_id, i64::from(enabled), now],
        )?;
        let device = conn.query_row(
            "SELECT device_id, label, platform, is_active_speaker, dnd_enabled, last_seen_at,
                    app_version, version_code
             FROM devices WHERE device_id = ?1",
            params![device_id],
            row_to_device,
        )??;
        Ok(device)
    }

    pub fn list_devices(&self) -> Result<Vec<DeviceInfo>, StoreError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT device_id, label, platform, is_active_speaker, dnd_enabled, last_seen_at,
                    app_version, version_code
             FROM devices
             ORDER BY is_active_speaker DESC, last_seen_at DESC",
        )?;
        let rows = stmt.query_map([], row_to_device)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r??);
        }
        Ok(out)
    }

    pub fn prune_stale_devices(
        &self,
        now: DateTime<Utc>,
        offline_web_ttl_secs: i64,
        offline_ttl_secs: i64,
        online_device_ids: &HashSet<String>,
    ) -> Result<usize, StoreError> {
        let web_cutoff = now - chrono::Duration::seconds(offline_web_ttl_secs.max(0));
        let other_cutoff = now - chrono::Duration::seconds(offline_ttl_secs.max(0));

        let mut conn = self.lock();
        let tx = conn.transaction()?;

        let mut stale_ids = Vec::new();
        {
            let mut stmt = tx.prepare("SELECT device_id, platform, last_seen_at FROM devices")?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (device_id, platform, last_seen_str) = row?;
                if online_device_ids.contains(device_id.trim()) {
                    continue;
                }
                let Ok(last_seen_at) = parse_rfc3339(&last_seen_str) else {
                    stale_ids.push(device_id);
                    continue;
                };
                let cutoff = if platform.trim().eq_ignore_ascii_case("web") {
                    web_cutoff
                } else {
                    other_cutoff
                };
                if last_seen_at < cutoff {
                    stale_ids.push(device_id);
                }
            }
        }

        let mut pruned = 0usize;
        if !stale_ids.is_empty() {
            let mut del = tx.prepare("DELETE FROM devices WHERE device_id = ?1")?;
            for id in stale_ids {
                pruned += del.execute(params![id])?;
            }
        }

        tx.commit()?;
        Ok(pruned)
    }

    pub fn active_speaker_device_id(&self) -> Result<Option<String>, StoreError> {
        let conn = self.lock();
        let id: Option<String> = conn
            .query_row(
                "SELECT device_id FROM devices WHERE is_active_speaker = 1 LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(id)
    }

    pub fn get_audio(&self, hash: &str) -> Result<Option<CachedAudio>, StoreError> {
        let meta: Option<(String, String, i64)> = {
            let conn = self.lock();
            conn.query_row(
                "SELECT content_type, file_path, duration_ms FROM audio_cache WHERE hash = ?1",
                params![hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
        };

        let Some((content_type, file_path, duration_ms)) = meta else {
            return Ok(None);
        };

        let path = PathBuf::from(&file_path);
        match fs::read(&path) {
            Ok(bytes) => {
                let now_ms = Utc::now().timestamp_millis();
                let conn = self.lock();
                let _ = conn.execute(
                    "UPDATE audio_cache SET last_accessed_at = ?1 WHERE hash = ?2",
                    params![now_ms, hash],
                );
                Ok(Some(CachedAudio {
                    hash: hash.to_string(),
                    content_type,
                    bytes,
                    duration_ms: duration_ms.max(0) as u64,
                }))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let conn = self.lock();
                let _ = conn.execute("DELETE FROM audio_cache WHERE hash = ?1", params![hash]);
                Ok(None)
            }
            Err(err) => Err(StoreError::Io(err)),
        }
    }

    pub fn put_audio(
        &self,
        hash: &str,
        content_type: &str,
        bytes: &[u8],
        duration_ms: u64,
    ) -> Result<(), StoreError> {
        let ext = extension_for_content_type(content_type);
        let file_path = self.audio_dir.join(format!("{hash}.{ext}"));
        let tmp_path = self.audio_dir.join(format!("{hash}.{ext}.part"));
        fs::write(&tmp_path, bytes)?;
        fs::rename(&tmp_path, &file_path)?;

        let now = Utc::now();
        let now_ms = now.timestamp_millis();
        let size_bytes = bytes.len() as i64;

        let mut to_remove = Vec::new();
        {
            let mut conn = self.lock();
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO audio_cache (hash, content_type, file_path, size_bytes, duration_ms, last_accessed_at, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(hash) DO UPDATE SET
                    content_type = excluded.content_type,
                    file_path = excluded.file_path,
                    size_bytes = excluded.size_bytes,
                    duration_ms = excluded.duration_ms,
                    last_accessed_at = excluded.last_accessed_at",
                params![
                    hash,
                    content_type,
                    file_path.to_string_lossy().to_string(),
                    size_bytes,
                    duration_ms as i64,
                    now_ms,
                    now.to_rfc3339(),
                ],
            )?;

            let mut total_bytes: u64 = tx
                .query_row(
                    "SELECT COALESCE(SUM(size_bytes), 0) FROM audio_cache",
                    [],
                    |r| r.get::<_, i64>(0),
                )?
                .max(0) as u64;

            if total_bytes > self.max_audio_cache_bytes {
                let mut victims = Vec::new();
                {
                    let mut stmt = tx.prepare(
                        "SELECT hash, file_path, size_bytes
                         FROM audio_cache
                         WHERE hash != ?1
                         ORDER BY last_accessed_at ASC, created_at ASC",
                    )?;
                    let rows = stmt.query_map(params![hash], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)?.max(0) as u64,
                        ))
                    })?;
                    for row in rows {
                        victims.push(row?);
                    }
                }

                for (victim_hash, victim_path, victim_size) in victims {
                    if total_bytes <= self.max_audio_cache_bytes {
                        break;
                    }
                    tx.execute("DELETE FROM audio_cache WHERE hash = ?1", params![victim_hash])?;
                    total_bytes = total_bytes.saturating_sub(victim_size);
                    to_remove.push(PathBuf::from(victim_path));
                }
            }

            tx.commit()?;
        }

        for path in to_remove {
            let _ = fs::remove_file(path);
        }

        Ok(())
    }

    pub fn audio_cache_total_bytes(&self) -> Result<u64, StoreError> {
        let conn = self.lock();
        let total: i64 = conn.query_row(
            "SELECT COALESCE(SUM(size_bytes), 0) FROM audio_cache",
            [],
            |r| r.get(0),
        )?;
        Ok(total.max(0) as u64)
    }

    pub fn upsert_push_subscription(
        &self,
        sub: &StoredPushSubscription,
    ) -> Result<(), StoreError> {
        let now = Utc::now().to_rfc3339();
        let conn = self.lock();
        conn.execute(
            "INSERT INTO push_subscriptions (endpoint, device_id, p256dh, auth_secret, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(endpoint) DO UPDATE SET
                device_id = excluded.device_id,
                p256dh = excluded.p256dh,
                auth_secret = excluded.auth_secret,
                updated_at = excluded.updated_at",
            params![sub.endpoint, sub.device_id, sub.p256dh, sub.auth_secret, now],
        )?;
        Ok(())
    }

    pub fn list_push_subscriptions(&self) -> Result<Vec<StoredPushSubscription>, StoreError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT device_id, endpoint, p256dh, auth_secret FROM push_subscriptions",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(StoredPushSubscription {
                device_id: r.get(0)?,
                endpoint: r.get(1)?,
                p256dh: r.get(2)?,
                auth_secret: r.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn delete_push_subscription(&self, endpoint: &str) -> Result<(), StoreError> {
        let conn = self.lock();
        conn.execute(
            "DELETE FROM push_subscriptions WHERE endpoint = ?1",
            params![endpoint],
        )?;
        Ok(())
    }

    pub fn get_kv(&self, key: &str) -> Result<Option<String>, StoreError> {
        let conn = self.lock();
        let val = conn
            .query_row(
                "SELECT value FROM kv_meta WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(val)
    }

    pub fn set_kv(&self, key: &str, value: &str) -> Result<(), StoreError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO kv_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, StoreError> {
        let conn = self.lock();
        let val = conn
            .query_row(
                "SELECT value FROM kv_settings WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(val)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), StoreError> {
        let now = Utc::now().to_rfc3339();
        let conn = self.lock();
        conn.execute(
            "INSERT INTO kv_settings (key, value, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET
                value = excluded.value,
                updated_at = excluded.updated_at",
            params![key, value, now],
        )?;
        Ok(())
    }

    pub fn delete_setting(&self, key: &str) -> Result<(), StoreError> {
        let conn = self.lock();
        conn.execute("DELETE FROM kv_settings WHERE key = ?1", params![key])?;
        Ok(())
    }

    pub fn get_dictionary_config(&self) -> Result<DictionaryConfig, StoreError> {
        let Some(json) = self.get_setting(STT_DICTIONARY_SETTING_KEY)? else {
            return Ok(DictionaryConfig::default());
        };
        let config: DictionaryConfig = serde_json::from_str(&json)?;
        Ok(config)
    }

    pub fn set_dictionary_config(&self, config: &DictionaryConfig) -> Result<(), StoreError> {
        let json = serde_json::to_string(config)?;
        self.set_setting(STT_DICTIONARY_SETTING_KEY, &json)
    }

    pub fn get_preferred_voice_provider(&self) -> Result<&'static str, StoreError> {
        let Some(raw) = self.get_setting(PREFERRED_VOICE_PROVIDER_SETTING_KEY)? else {
            return Ok(DEFAULT_PREFERRED_VOICE_PROVIDER);
        };
        Ok(normalize_preferred_voice_provider(&raw).unwrap_or(DEFAULT_PREFERRED_VOICE_PROVIDER))
    }

    pub fn set_preferred_voice_provider(&self, provider: &str) -> Result<&'static str, StoreError> {
        let normalized = normalize_preferred_voice_provider(provider).ok_or_else(|| {
            StoreError::InvalidData(format!(
                "invalid preferred_voice_provider '{provider}': expected all, google_chirp, or local"
            ))
        })?;
        self.set_setting(PREFERRED_VOICE_PROVIDER_SETTING_KEY, normalized)?;
        Ok(normalized)
    }

    pub fn get_speaker_profile(&self) -> Result<StoredSpeakerProfile, StoreError> {
        let conn = self.lock();
        load_speaker_profile_conn(&conn)
    }

    pub fn add_speaker_sample(
        &self,
        embedding: Vec<f32>,
    ) -> Result<StoredSpeakerProfile, StoreError> {
        let conn = self.lock();
        let mut profile = load_speaker_profile_conn(&conn)?;
        let was_empty = profile.samples.is_empty();
        profile.samples.push(l2_normalize(&embedding));
        if profile.samples.len() > MAX_SPEAKER_SAMPLES {
            let excess = profile.samples.len() - MAX_SPEAKER_SAMPLES;
            profile.samples.drain(0..excess);
        }
        profile.centroid = Some(average_embeddings(&profile.samples));
        if was_empty {
            profile.enabled = true;
        }
        profile.updated_at = Some(Utc::now());
        profile.normalize();
        save_speaker_profile_conn(&conn, &profile)?;
        Ok(profile)
    }

    pub fn update_speaker_settings(
        &self,
        req: &UpdateSpeakerSettingsRequest,
    ) -> Result<StoredSpeakerProfile, StoreError> {
        let conn = self.lock();
        let mut profile = load_speaker_profile_conn(&conn)?;
        if let Some(enabled) = req.enabled {
            profile.enabled = enabled;
        }
        if let Some(threshold) = req.threshold
            && threshold.is_finite()
        {
            profile.threshold = threshold.clamp(MIN_SPEAKER_THRESHOLD, MAX_SPEAKER_THRESHOLD);
        }
        if let Some(apply_to_ptt) = req.apply_to_ptt {
            profile.apply_to_ptt = apply_to_ptt;
        }
        profile.updated_at = Some(Utc::now());
        profile.normalize();
        save_speaker_profile_conn(&conn, &profile)?;
        Ok(profile)
    }

    pub fn clear_speaker_profile(&self) -> Result<StoredSpeakerProfile, StoreError> {
        let conn = self.lock();
        let mut profile = load_speaker_profile_conn(&conn)?;
        profile.samples.clear();
        profile.centroid = None;
        profile.enabled = false;
        profile.updated_at = Some(Utc::now());
        profile.normalize();
        save_speaker_profile_conn(&conn, &profile)?;
        Ok(profile)
    }

    pub fn upsert_session(
        &self,
        req: &RegisterSessionRequest,
    ) -> Result<RoutableSession, StoreError> {
        let now = Utc::now();
        let now_ms = now.timestamp_millis();
        let peer = req.peer.trim();
        let host = req.host.trim();
        let project = req.project.trim();
        let title = req
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let nickname = req
            .nickname
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let conn = self.lock();
        conn.execute(
            "INSERT INTO sessions (peer, harness, host, project, title, nickname, listening, last_seen_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(peer) DO UPDATE SET
                harness = excluded.harness,
                host = excluded.host,
                project = excluded.project,
                title = COALESCE(excluded.title, sessions.title),
                nickname = COALESCE(excluded.nickname, sessions.nickname),
                listening = excluded.listening,
                last_seen_at = excluded.last_seen_at",
            params![
                peer,
                req.harness.as_str(),
                host,
                project,
                title,
                nickname,
                i64::from(req.listening),
                now_ms,
            ],
        )?;

        let session = conn.query_row(
            "SELECT peer, harness, host, project, title, nickname, listening, last_seen_at
             FROM sessions WHERE peer = ?1",
            params![peer],
            row_to_session,
        )??;
        Ok(session)
    }

    pub fn update_session_nickname(
        &self,
        peer: &str,
        nickname: Option<&str>,
    ) -> Result<usize, StoreError> {
        let peer = peer.trim();
        let clean = nickname.map(str::trim).filter(|s| !s.is_empty());
        let conn = self.lock();
        let updated = conn.execute(
            "UPDATE sessions SET nickname = ?1 WHERE peer = ?2",
            params![clean, peer],
        )?;
        Ok(updated)
    }

    pub fn set_session_listening(&self, peer: &str, listening: bool) -> Result<(), StoreError> {
        let now_ms = Utc::now().timestamp_millis();
        let peer = peer.trim();
        let conn = self.lock();
        let updated = conn.execute(
            "UPDATE sessions SET listening = ?1, last_seen_at = ?2 WHERE peer = ?3",
            params![i64::from(listening), now_ms, peer],
        )?;
        if updated == 0 && listening {
            conn.execute(
                "INSERT INTO sessions (peer, harness, host, project, title, nickname, listening, last_seen_at)
                 VALUES (?1, ?2, ?3, ?4, NULL, NULL, 1, ?5)",
                params![peer, HarnessKind::Other.as_str(), "unknown", peer, now_ms],
            )?;
        }
        Ok(())
    }

    pub fn get_session(&self, peer: &str) -> Result<Option<RoutableSession>, StoreError> {
        let conn = self.lock();
        let row = conn
            .query_row(
                "SELECT peer, harness, host, project, title, nickname, listening, last_seen_at
                 FROM sessions WHERE peer = ?1",
                params![peer.trim()],
                row_to_session,
            )
            .optional()?;
        match row {
            Some(res) => Ok(Some(res?)),
            None => Ok(None),
        }
    }

    pub fn list_recent_sessions(&self, max_age_secs: i64) -> Result<Vec<RoutableSession>, StoreError> {
        let cutoff_ms = Utc::now().timestamp_millis() - max_age_secs.max(0) * 1_000;
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT peer, harness, host, project, title, nickname, listening, last_seen_at
             FROM sessions
             WHERE last_seen_at >= ?1
             ORDER BY listening DESC, last_seen_at DESC, peer ASC",
        )?;
        let rows = stmt.query_map(params![cutoff_ms], row_to_session)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r??);
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_attachment(
        &self,
        id: &str,
        ext: &str,
        mime: &str,
        width: Option<u32>,
        height: Option<u32>,
        bytes: u64,
        filename: Option<&str>,
        created_at: i64,
    ) -> Result<(), StoreError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO attachments (id, ext, mime, width, height, bytes, filename, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                id,
                ext,
                mime,
                width.map(i64::from),
                height.map(i64::from),
                bytes as i64,
                filename,
                created_at,
            ],
        )?;
        Ok(())
    }

    pub fn get_attachment(&self, id: &str) -> Result<Option<StoredAttachment>, StoreError> {
        let conn = self.lock();
        let row = conn
            .query_row(
                "SELECT id, ext, mime, width, height, bytes, filename, created_at
                 FROM attachments WHERE id = ?1",
                params![id],
                row_to_attachment,
            )
            .optional()?;
        Ok(row)
    }

    pub fn resolve_attachments(&self, ids: &[String]) -> Result<Vec<AttachmentRef>, StoreError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, ext, mime, width, height, bytes, filename, created_at
             FROM attachments WHERE id = ?1",
        )?;
        let mut seen = HashSet::new();
        let mut resolved = Vec::new();
        for raw_id in ids {
            if resolved.len() >= MAX_MESSAGE_ATTACHMENTS {
                break;
            }
            let id = raw_id.trim();
            if !is_valid_attachment_id(id) || !seen.insert(id.to_string()) {
                continue;
            }
            if let Some(att) = stmt.query_row(params![id], row_to_attachment).optional()? {
                resolved.push(att.to_ref());
            }
        }
        Ok(resolved)
    }

    pub fn prune_old_attachments(
        &self,
        older_than_ms: i64,
    ) -> Result<Vec<(String, String)>, StoreError> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let mut victims = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT id, ext FROM attachments WHERE created_at < ?1",
            )?;
            let rows = stmt.query_map(params![older_than_ms], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            for r in rows {
                victims.push(r?);
            }
        }
        if !victims.is_empty() {
            tx.execute(
                "DELETE FROM attachments WHERE created_at < ?1",
                params![older_than_ms],
            )?;
        }
        tx.commit()?;
        Ok(victims)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_dispatch(
        &self,
        id: Option<&str>,
        peer: &str,
        source: SessionSource,
        project: Option<&str>,
        title: Option<&str>,
        text: &str,
        from_device: Option<&str>,
        already_delivered: bool,
        attachments: &[AttachmentRef],
    ) -> Result<SentDispatchItem, StoreError> {
        let now = Utc::now();
        let now_ms = now.timestamp_millis();
        let created_at = DateTime::from_timestamp_millis(now_ms).unwrap_or(now);
        let delivered_ms = already_delivered.then_some(now_ms);
        let delivered_at = already_delivered.then_some(created_at);

        let explicit_id = id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mut final_id = explicit_id.clone().unwrap_or_else(new_dispatch_id);

        let peer = peer.trim().to_string();
        let project = project
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let title = title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let text = text.trim().to_string();
        let from_device = from_device
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let attachments_json = serde_json::to_string(attachments)?;

        let conn = self.lock();
        let insert_sql = "INSERT INTO dispatches (
                              id, peer, source, project, title, text, from_device, created_at, delivered_at, attachments_json
                          ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)";
        match conn.execute(
            insert_sql,
            params![
                final_id,
                peer,
                source.as_str(),
                project,
                title,
                text,
                from_device,
                now_ms,
                delivered_ms,
                attachments_json,
            ],
        ) {
            Ok(_) => {}
            Err(err)
                if explicit_id.is_some()
                    && err.to_string().to_ascii_lowercase().contains("unique") =>
            {
                final_id = new_dispatch_id();
                conn.execute(
                    insert_sql,
                    params![
                        final_id,
                        peer,
                        source.as_str(),
                        project,
                        title,
                        text,
                        from_device,
                        now_ms,
                        delivered_ms,
                        attachments_json,
                    ],
                )?;
            }
            Err(err) => return Err(StoreError::Sqlite(err)),
        }

        Ok(SentDispatchItem {
            id: final_id,
            peer,
            source,
            project,
            title,
            text,
            from_device,
            delivered: already_delivered,
            created_at,
            delivered_at,
            attachments: attachments.to_vec(),
        })
    }

    pub fn list_recent_dispatches(&self, limit: usize) -> Result<Vec<SentDispatchItem>, StoreError> {
        let conn = self.lock();
        let limit_i64 = limit.clamp(1, 200) as i64;
        let mut stmt = conn.prepare(
            "SELECT id, peer, source, project, title, text, from_device, created_at, delivered_at, attachments_json
             FROM dispatches
             ORDER BY created_at DESC, id DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit_i64], row_to_sent_dispatch)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r??);
        }
        Ok(out)
    }

    pub fn drain_undelivered_dispatches(
        &self,
        peer: &str,
    ) -> Result<Vec<InboundDispatch>, StoreError> {
        let now_ms = Utc::now().timestamp_millis();
        let peer = peer.trim();
        let mut conn = self.lock();
        let tx = conn.transaction()?;

        let mut dispatches = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT id, peer, text, from_device, created_at, attachments_json
                 FROM dispatches
                 WHERE peer = ?1 AND source = 'voxloop' AND delivered_at IS NULL
                 ORDER BY created_at ASC, id ASC",
            )?;
            let rows = stmt.query_map(params![peer], row_to_dispatch)?;
            for r in rows {
                dispatches.push(r??);
            }
        }

        if !dispatches.is_empty() {
            let mut mark = tx.prepare(
                "UPDATE dispatches SET delivered_at = ?1 WHERE id = ?2",
            )?;
            for item in &dispatches {
                mark.execute(params![now_ms, item.id])?;
            }
        }

        tx.commit()?;
        Ok(dispatches)
    }
}

fn load_speaker_profile_conn(conn: &Connection) -> Result<StoredSpeakerProfile, StoreError> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM kv_settings WHERE key = ?1",
            params![SPEAKER_PROFILE_SETTING_KEY],
            |r| r.get(0),
        )
        .optional()?;
    let Some(json) = raw else {
        return Ok(StoredSpeakerProfile::default());
    };
    let mut profile: StoredSpeakerProfile = serde_json::from_str(&json)?;
    profile.normalize();
    Ok(profile)
}

fn save_speaker_profile_conn(
    conn: &Connection,
    profile: &StoredSpeakerProfile,
) -> Result<(), StoreError> {
    let json = serde_json::to_string(profile)?;
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO kv_settings (key, value, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET
            value = excluded.value,
            updated_at = excluded.updated_at",
        params![SPEAKER_PROFILE_SETTING_KEY, json, now],
    )?;
    Ok(())
}

fn init_schema(conn: &Connection) -> Result<(), StoreError> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS messages (
            id TEXT PRIMARY KEY,
            mode TEXT NOT NULL,
            status TEXT NOT NULL,
            agent_peer TEXT NOT NULL,
            harness TEXT NOT NULL,
            host TEXT NOT NULL,
            project TEXT NOT NULL,
            session_title TEXT,
            sender_nickname TEXT,
            spoken_text TEXT NOT NULL,
            lang TEXT NOT NULL,
            voice_id TEXT NOT NULL,
            choices_json TEXT NOT NULL,
            links_json TEXT NOT NULL DEFAULT '[]',
            attachments_json TEXT NOT NULL DEFAULT '[]',
            audio_hash TEXT,
            audio_url TEXT,
            duration_ms INTEGER,
            intro_audio_url TEXT,
            intro_duration_ms INTEGER,
            reply_text TEXT,
            reply_via TEXT,
            reply_attachments_json TEXT NOT NULL DEFAULT '[]',
            created_at TEXT NOT NULL,
            replied_at TEXT
        );

        CREATE INDEX IF NOT EXISTS idx_messages_status_created
            ON messages(status, created_at DESC);

        CREATE INDEX IF NOT EXISTS idx_messages_created
            ON messages(created_at DESC);

        CREATE TABLE IF NOT EXISTS devices (
            device_id TEXT PRIMARY KEY,
            label TEXT NOT NULL,
            platform TEXT NOT NULL,
            is_active_speaker INTEGER NOT NULL DEFAULT 0,
            dnd_enabled INTEGER NOT NULL DEFAULT 0,
            last_seen_at TEXT NOT NULL,
            app_version TEXT,
            version_code INTEGER
        );

        CREATE TABLE IF NOT EXISTS audio_cache (
            hash TEXT PRIMARY KEY,
            content_type TEXT NOT NULL,
            file_path TEXT NOT NULL,
            size_bytes INTEGER NOT NULL,
            duration_ms INTEGER NOT NULL,
            last_accessed_at INTEGER NOT NULL,
            created_at TEXT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_audio_cache_lru
            ON audio_cache(last_accessed_at ASC);

        CREATE TABLE IF NOT EXISTS push_subscriptions (
            endpoint TEXT PRIMARY KEY,
            device_id TEXT NOT NULL,
            p256dh TEXT NOT NULL,
            auth_secret TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS kv_meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS kv_settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS sessions (
            peer TEXT PRIMARY KEY,
            harness TEXT NOT NULL,
            host TEXT NOT NULL,
            project TEXT NOT NULL,
            title TEXT,
            nickname TEXT,
            listening INTEGER NOT NULL DEFAULT 0,
            last_seen_at INTEGER NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_sessions_last_seen
            ON sessions(last_seen_at DESC);

        CREATE TABLE IF NOT EXISTS dispatches (
            id TEXT PRIMARY KEY,
            peer TEXT NOT NULL,
            source TEXT NOT NULL DEFAULT 'voxloop',
            project TEXT,
            title TEXT,
            text TEXT NOT NULL,
            from_device TEXT,
            attachments_json TEXT NOT NULL DEFAULT '[]',
            created_at INTEGER NOT NULL,
            delivered_at INTEGER
        );

        CREATE INDEX IF NOT EXISTS idx_dispatches_peer_pending
            ON dispatches(peer, delivered_at, created_at ASC);

        CREATE INDEX IF NOT EXISTS idx_dispatches_created
            ON dispatches(created_at DESC, id DESC);

        CREATE TABLE IF NOT EXISTS attachments (
            id TEXT PRIMARY KEY,
            ext TEXT NOT NULL,
            mime TEXT NOT NULL,
            width INTEGER,
            height INTEGER,
            bytes INTEGER NOT NULL,
            filename TEXT,
            created_at INTEGER NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_attachments_created
            ON attachments(created_at ASC);
        ",
    )?;

    for ddl in [
        "ALTER TABLE dispatches ADD COLUMN source TEXT NOT NULL DEFAULT 'voxloop'",
        "ALTER TABLE dispatches ADD COLUMN project TEXT",
        "ALTER TABLE dispatches ADD COLUMN title TEXT",
        "ALTER TABLE dispatches ADD COLUMN attachments_json TEXT NOT NULL DEFAULT '[]'",
        "ALTER TABLE messages ADD COLUMN intro_audio_url TEXT",
        "ALTER TABLE messages ADD COLUMN intro_duration_ms INTEGER",
        "ALTER TABLE messages ADD COLUMN links_json TEXT NOT NULL DEFAULT '[]'",
        "ALTER TABLE messages ADD COLUMN sender_nickname TEXT",
        "ALTER TABLE messages ADD COLUMN reply_attachments_json TEXT NOT NULL DEFAULT '[]'",
        "ALTER TABLE messages ADD COLUMN attachments_json TEXT NOT NULL DEFAULT '[]'",
        "ALTER TABLE sessions ADD COLUMN nickname TEXT",
        "ALTER TABLE attachments ADD COLUMN filename TEXT",
        "ALTER TABLE devices ADD COLUMN app_version TEXT",
        "ALTER TABLE devices ADD COLUMN version_code INTEGER",
    ] {
        if let Err(err) = conn.execute(ddl, []) {
            let msg = err.to_string().to_ascii_lowercase();
            if !msg.contains("duplicate column") {
                return Err(StoreError::Sqlite(err));
            }
        }
    }

    Ok(())
}

fn extension_for_content_type(content_type: &str) -> &'static str {
    let lower = content_type.to_ascii_lowercase();
    if lower.contains("opus") || lower.contains("ogg") {
        "opus"
    } else if lower.contains("mpeg") || lower.contains("mp3") {
        "mp3"
    } else if lower.contains("wav") {
        "wav"
    } else {
        "bin"
    }
}

fn parse_rfc3339(raw: &str) -> Result<DateTime<Utc>, StoreError> {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| StoreError::InvalidData(format!("invalid timestamp '{raw}': {e}")))
}

fn row_to_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<Result<VoiceMessage, StoreError>> {
    let id: String = row.get(0)?;
    let mode_str: String = row.get(1)?;
    let status_str: String = row.get(2)?;
    let agent_peer: String = row.get(3)?;
    let harness_str: String = row.get(4)?;
    let host: String = row.get(5)?;
    let project: String = row.get(6)?;
    let session_title: Option<String> = row.get(7)?;
    let spoken_text: String = row.get(8)?;
    let lang: String = row.get(9)?;
    let voice_id: String = row.get(10)?;
    let choices_json: String = row.get(11)?;
    let audio_hash: Option<String> = row.get(12)?;
    let audio_url: Option<String> = row.get(13)?;
    let duration_ms: Option<i64> = row.get(14)?;
    let intro_audio_url: Option<String> = row.get(15)?;
    let intro_duration_ms: Option<i64> = row.get(16)?;
    let reply_text: Option<String> = row.get(17)?;
    let reply_via_str: Option<String> = row.get(18)?;
    let created_at_str: String = row.get(19)?;
    let replied_at_str: Option<String> = row.get(20)?;
    let links_json: String = row.get(21)?;
    let sender_nickname: Option<String> = row.get(22)?;
    let reply_attachments_json: String = row.get(23)?;
    let attachments_json: String = row.get(24)?;

    let parsed = (|| -> Result<VoiceMessage, StoreError> {
        let mode = MessageMode::from_db(&mode_str)
            .map_err(|e| StoreError::InvalidData(e.to_string()))?;
        let status = MessageStatus::from_db(&status_str)
            .map_err(|e| StoreError::InvalidData(e.to_string()))?;
        let harness = HarnessKind::from_db(&harness_str);
        let choices: Vec<String> = serde_json::from_str(&choices_json)?;
        let links: Vec<MessageLink> = serde_json::from_str(&links_json)?;
        let attachments: Vec<AttachmentRef> = serde_json::from_str(&attachments_json)?;
        let reply_attachments: Vec<AttachmentRef> = serde_json::from_str(&reply_attachments_json)?;
        let reply_via = match reply_via_str {
            Some(s) => Some(
                ReplyVia::from_db(&s).map_err(|e| StoreError::InvalidData(e.to_string()))?,
            ),
            None => None,
        };
        let created_at = parse_rfc3339(&created_at_str)?;
        let replied_at = match replied_at_str {
            Some(s) => Some(parse_rfc3339(&s)?),
            None => None,
        };

        Ok(VoiceMessage {
            id,
            mode,
            status,
            agent_peer,
            harness,
            host,
            project,
            session_title,
            sender_nickname,
            spoken_text,
            lang,
            voice_id,
            choices,
            links,
            attachments,
            audio_hash,
            audio_url,
            duration_ms: duration_ms.map(|v| v.max(0) as u64),
            intro_audio_url,
            intro_duration_ms: intro_duration_ms.map(|v| v.max(0) as u64),
            reply_text,
            reply_via,
            reply_attachments,
            created_at,
            replied_at,
        })
    })();

    Ok(parsed)
}

fn row_to_device(row: &rusqlite::Row<'_>) -> rusqlite::Result<Result<DeviceInfo, StoreError>> {
    let device_id: String = row.get(0)?;
    let label: String = row.get(1)?;
    let platform: String = row.get(2)?;
    let is_active_speaker: i64 = row.get(3)?;
    let dnd_enabled: i64 = row.get(4)?;
    let last_seen_str: String = row.get(5)?;
    let app_version: Option<String> = row.get(6)?;
    let version_code_i64: Option<i64> = row.get(7)?;
    let version_code = version_code_i64.and_then(|v| u32::try_from(v).ok());

    let parsed = parse_rfc3339(&last_seen_str).map(|last_seen_at| DeviceInfo {
        device_id,
        label,
        platform,
        is_active_speaker: is_active_speaker != 0,
        dnd_enabled: dnd_enabled != 0,
        last_seen_at,
        online: false,
        app_version,
        version_code,
    });

    Ok(parsed)
}

fn parse_epoch_ms(ms: i64) -> Result<DateTime<Utc>, StoreError> {
    DateTime::from_timestamp_millis(ms)
        .ok_or_else(|| StoreError::InvalidData(format!("invalid epoch millis: {ms}")))
}

fn row_to_session(row: &rusqlite::Row<'_>) -> rusqlite::Result<Result<RoutableSession, StoreError>> {
    let peer: String = row.get(0)?;
    let harness_str: String = row.get(1)?;
    let host: String = row.get(2)?;
    let project: String = row.get(3)?;
    let title: Option<String> = row.get(4)?;
    let nickname: Option<String> = row.get(5)?;
    let listening: i64 = row.get(6)?;
    let last_seen_ms: i64 = row.get(7)?;

    let parsed = parse_epoch_ms(last_seen_ms).map(|last_seen_at| RoutableSession {
        id: format!("voxloop:{peer}"),
        peer,
        harness: HarnessKind::from_db(&harness_str),
        host,
        project,
        title,
        nickname,
        source: SessionSource::Voxloop,
        listening: listening != 0,
        last_seen_at,
        last_interaction_at: None,
        last_voice_id: None,
        assigned_voice: None,
        voice_label: None,
        voice_style_hint: None,
    });

    Ok(parsed)
}

fn row_to_attachment(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredAttachment> {
    let width: Option<i64> = row.get(3)?;
    let height: Option<i64> = row.get(4)?;
    let bytes: i64 = row.get(5)?;
    Ok(StoredAttachment {
        id: row.get(0)?,
        ext: row.get(1)?,
        mime: row.get(2)?,
        width: width.and_then(|v| u32::try_from(v).ok()),
        height: height.and_then(|v| u32::try_from(v).ok()),
        bytes: bytes.max(0) as u64,
        filename: row.get(6)?,
        created_at: row.get(7)?,
    })
}

fn row_to_dispatch(row: &rusqlite::Row<'_>) -> rusqlite::Result<Result<InboundDispatch, StoreError>> {
    let id: String = row.get(0)?;
    let peer: String = row.get(1)?;
    let text: String = row.get(2)?;
    let from_device: Option<String> = row.get(3)?;
    let created_ms: i64 = row.get(4)?;
    let attachments_json: String = row.get(5)?;

    let parsed = (|| -> Result<InboundDispatch, StoreError> {
        let created_at = parse_epoch_ms(created_ms)?;
        let attachments: Vec<AttachmentRef> = serde_json::from_str(&attachments_json)?;
        Ok(InboundDispatch {
            id,
            peer,
            text,
            from_device,
            created_at,
            attachments,
        })
    })();

    Ok(parsed)
}

fn row_to_sent_dispatch(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<Result<SentDispatchItem, StoreError>> {
    let id: String = row.get(0)?;
    let peer: String = row.get(1)?;
    let source_str: String = row.get(2)?;
    let project: Option<String> = row.get(3)?;
    let title: Option<String> = row.get(4)?;
    let text: String = row.get(5)?;
    let from_device: Option<String> = row.get(6)?;
    let created_ms: i64 = row.get(7)?;
    let delivered_ms: Option<i64> = row.get(8)?;
    let attachments_json: String = row.get(9)?;

    let parsed = (|| -> Result<SentDispatchItem, StoreError> {
        let created_at = parse_epoch_ms(created_ms)?;
        let delivered_at = match delivered_ms {
            Some(ms) => Some(parse_epoch_ms(ms)?),
            None => None,
        };
        let attachments: Vec<AttachmentRef> = serde_json::from_str(&attachments_json)?;
        Ok(SentDispatchItem {
            id,
            peer,
            source: SessionSource::from_db(&source_str),
            project,
            title,
            text,
            from_device,
            delivered: delivered_at.is_some(),
            created_at,
            delivered_at,
            attachments,
        })
    })();

    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use tempfile::TempDir;

    fn set_device_last_seen(store: &Store, device_id: &str, ts: &str) {
        let conn = store.lock();
        conn.execute(
            "UPDATE devices SET last_seen_at = ?1 WHERE device_id = ?2",
            params![ts, device_id],
        )
        .unwrap();
    }

    #[test]
    fn prune_stale_devices_respects_online_status_and_platform_ttls() {
        let tmp = TempDir::new().unwrap();
        let store = Store::open(&tmp.path().join("test.db"), &tmp.path().join("audio")).unwrap();

        let now = DateTime::parse_from_rfc3339("2026-06-15T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        store
            .register_device("web-stale", "Old Tab", "web", None, None)
            .unwrap();
        store
            .register_device("web-fresh", "Recent Tab", "web", None, None)
            .unwrap();
        store
            .register_device("web-online-old", "Pinned Tab", "web", None, None)
            .unwrap();
        store
            .register_device("desktop-stale", "Old Laptop", "linux", None, None)
            .unwrap();
        store
            .register_device("desktop-recent", "Workstation", "linux", None, None)
            .unwrap();
        store
            .register_device("phone-online-old", "Phone", "android", None, None)
            .unwrap();

        // Mix fractional / Z / +00:00 RFC3339 formats to verify parsed timestamp comparisons.
        set_device_last_seen(
            &store,
            "web-stale",
            &(now - Duration::seconds(301)).to_rfc3339(),
        );
        set_device_last_seen(
            &store,
            "web-fresh",
            &(now - Duration::seconds(240)).format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        );
        set_device_last_seen(
            &store,
            "web-online-old",
            &(now - Duration::hours(12)).to_rfc3339(),
        );
        set_device_last_seen(
            &store,
            "desktop-stale",
            &(now - Duration::seconds(4 * 3600 + 1)).to_rfc3339(),
        );
        set_device_last_seen(
            &store,
            "desktop-recent",
            &(now - Duration::hours(3)).to_rfc3339(),
        );
        set_device_last_seen(
            &store,
            "phone-online-old",
            &(now - Duration::hours(24)).to_rfc3339(),
        );

        let online: HashSet<String> = ["web-online-old".to_string(), "phone-online-old".to_string()]
            .into_iter()
            .collect();

        let pruned = store.prune_stale_devices(now, 300, 4 * 3600, &online).unwrap();
        assert_eq!(pruned, 2);

        let remaining: HashSet<String> = store
            .list_devices()
            .unwrap()
            .into_iter()
            .map(|d| d.device_id)
            .collect();

        assert!(!remaining.contains("web-stale"));
        assert!(!remaining.contains("desktop-stale"));
        assert!(remaining.contains("web-fresh"));
        assert!(remaining.contains("web-online-old"));
        assert!(remaining.contains("desktop-recent"));
        assert!(remaining.contains("phone-online-old"));
    }

    fn make_message(
        id: &str,
        peer: &str,
        created_at: DateTime<Utc>,
        replied_at: Option<DateTime<Utc>>,
    ) -> VoiceMessage {
        VoiceMessage {
            id: id.to_string(),
            mode: MessageMode::Ask,
            status: if replied_at.is_some() {
                MessageStatus::Replied
            } else {
                MessageStatus::Waiting
            },
            agent_peer: peer.to_string(),
            harness: HarnessKind::Agy,
            host: "dev-box".to_string(),
            project: "demo".to_string(),
            session_title: Some("Demo".to_string()),
            sender_nickname: None,
            spoken_text: "hello".to_string(),
            lang: "en".to_string(),
            voice_id: "af_heart".to_string(),
            choices: Vec::new(),
            links: Vec::new(),
            attachments: Vec::new(),
            audio_hash: None,
            audio_url: None,
            duration_ms: None,
            intro_audio_url: None,
            intro_duration_ms: None,
            reply_text: None,
            reply_via: None,
            reply_attachments: Vec::new(),
            created_at,
            replied_at,
        }
    }

    #[test]
    fn latest_interactions_by_peer_aggregates_messages_and_dispatches() {
        let tmp = TempDir::new().unwrap();
        let store = Store::open(&tmp.path().join("test.db"), &tmp.path().join("audio")).unwrap();

        let t1 = DateTime::parse_from_rfc3339("2026-06-15T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let t2 = DateTime::parse_from_rfc3339("2026-06-15T10:05:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let t3 = DateTime::parse_from_rfc3339("2026-06-15T10:10:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let t4 = DateTime::parse_from_rfc3339("2026-06-15T10:15:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let t5 = DateTime::parse_from_rfc3339("2026-06-15T10:20:00Z")
            .unwrap()
            .with_timezone(&Utc);

        // peer-msg-created: only messages.created_at
        store
            .insert_message(&make_message("m1", "peer-msg-created", t2, None))
            .unwrap();

        // peer-msg-replied: messages.replied_at beats messages.created_at and older dispatch
        store
            .insert_message(&make_message("m2", "peer-msg-replied", t1, Some(t4)))
            .unwrap();
        store
            .insert_dispatch(
                Some("d1"),
                "peer-msg-replied",
                SessionSource::Voxloop,
                None,
                None,
                "hi",
                None,
                false,
                &[],
            )
            .unwrap();

        // peer-dispatch-created: undelivered dispatch beats older message
        store
            .insert_message(&make_message("m3", "peer-dispatch-created", t1, Some(t2)))
            .unwrap();
        store
            .insert_dispatch(
                Some("d2"),
                "peer-dispatch-created",
                SessionSource::Voxloop,
                None,
                None,
                "ping",
                None,
                false,
                &[],
            )
            .unwrap();

        // peer-dispatch-delivered: delivered_at beats created_at and messages
        store
            .insert_message(&make_message("m4", "peer-dispatch-delivered", t1, Some(t2)))
            .unwrap();
        store
            .insert_dispatch(
                Some("d3"),
                "peer-dispatch-delivered",
                SessionSource::AgentBus,
                None,
                None,
                "deliver me",
                None,
                true,
                &[],
            )
            .unwrap();

        // Blank peer rows must be ignored.
        store
            .insert_message(&make_message("m-empty", "   ", t5, None))
            .unwrap();
        store
            .insert_dispatch(
                Some("d-empty"),
                "",
                SessionSource::Voxloop,
                None,
                None,
                "ignored",
                None,
                false,
                &[],
            )
            .unwrap();

        // Pin exact dispatch timestamps for deterministic assertions across all four columns.
        {
            let conn = store.lock();
            conn.execute(
                "UPDATE dispatches SET created_at = ?1, delivered_at = NULL WHERE id = 'd1'",
                params![t2.timestamp_millis()],
            )
            .unwrap();
            conn.execute(
                "UPDATE dispatches SET created_at = ?1, delivered_at = NULL WHERE id = 'd2'",
                params![t3.timestamp_millis()],
            )
            .unwrap();
            conn.execute(
                "UPDATE dispatches SET created_at = ?1, delivered_at = ?2 WHERE id = 'd3'",
                params![t3.timestamp_millis(), t5.timestamp_millis()],
            )
            .unwrap();
        }

        let latest = store.latest_interactions_by_peer().unwrap();
        assert_eq!(latest.len(), 4);
        assert_eq!(latest.get("peer-msg-created"), Some(&t2));
        assert_eq!(latest.get("peer-msg-replied"), Some(&t4));
        assert_eq!(latest.get("peer-dispatch-created"), Some(&t3));
        assert_eq!(latest.get("peer-dispatch-delivered"), Some(&t5));
    }

    #[test]
    fn message_attachments_round_trip_and_migration() {
        let tmp = TempDir::new().unwrap();
        let db_path = tmp.path().join("mig.db");
        let audio_dir = tmp.path().join("audio");

        // 1. Seed a pre-migration messages table lacking `attachments_json`.
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE messages (
                    id TEXT PRIMARY KEY,
                    mode TEXT NOT NULL,
                    status TEXT NOT NULL,
                    agent_peer TEXT NOT NULL,
                    harness TEXT NOT NULL,
                    host TEXT NOT NULL,
                    project TEXT NOT NULL,
                    session_title TEXT,
                    sender_nickname TEXT,
                    spoken_text TEXT NOT NULL,
                    lang TEXT NOT NULL,
                    voice_id TEXT NOT NULL,
                    choices_json TEXT NOT NULL,
                    links_json TEXT NOT NULL DEFAULT '[]',
                    audio_hash TEXT,
                    audio_url TEXT,
                    duration_ms INTEGER,
                    intro_audio_url TEXT,
                    intro_duration_ms INTEGER,
                    reply_text TEXT,
                    reply_via TEXT,
                    reply_attachments_json TEXT NOT NULL DEFAULT '[]',
                    created_at TEXT NOT NULL,
                    replied_at TEXT
                );
                INSERT INTO messages (
                    id, mode, status, agent_peer, harness, host, project,
                    session_title, sender_nickname, spoken_text, lang, voice_id,
                    choices_json, links_json, reply_attachments_json, created_at, replied_at
                ) VALUES (
                    'msg-existing-1', 'notify', 'dismissed', 'agent-a', 'claude', 'box-1', 'demo',
                    NULL, NULL, 'Before migration', 'en', 'af_heart',
                    '[]', '[]', '[]', '2026-06-15T10:00:00Z', '2026-06-15T10:00:00Z'
                );",
            )
            .unwrap();
        }

        // 2. Opening Store upgrades the existing table seamlessly and reads legacy rows with empty attachments.
        let store = Store::open(&db_path, &audio_dir).unwrap();
        let existing = store.get_message("msg-existing-1").unwrap().unwrap();
        assert!(existing.attachments.is_empty());

        // 3. Round-trip a VoiceMessage with attachments via get_message and both list_messages queries.
        let now = DateTime::parse_from_rfc3339("2026-06-15T11:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let att = AttachmentRef {
            id: "att-01ROUNDTRIP00000000000001".to_string(),
            url: format!("{API_PREFIX}/attachments/att-01ROUNDTRIP00000000000001"),
            mime: "image/png".to_string(),
            width: Some(1280),
            height: Some(720),
            bytes: 4096,
            filename: Some("capture.png".to_string()),
            local_path: None,
        };
        let mut msg = make_message("msg-with-att", "agent-a", now, Some(now));
        msg.mode = MessageMode::Notify;
        msg.status = MessageStatus::Dismissed;
        msg.voice_id = String::new();
        msg.spoken_text = "Captured active window".to_string();
        msg.attachments = vec![att.clone()];

        store.insert_message(&msg).unwrap();

        let fetched = store.get_message("msg-with-att").unwrap().unwrap();
        assert_eq!(fetched.attachments, vec![att.clone()]);

        let all_listed = store.list_messages(None, 20).unwrap();
        let listed_match = all_listed
            .iter()
            .find(|m| m.id == "msg-with-att")
            .expect("message should appear in unfiltered list");
        assert_eq!(listed_match.attachments, vec![att.clone()]);

        let dismissed_listed = store
            .list_messages(Some(MessageStatus::Dismissed), 20)
            .unwrap();
        let filtered_match = dismissed_listed
            .iter()
            .find(|m| m.id == "msg-with-att")
            .expect("message should appear in status-filtered list");
        assert_eq!(filtered_match.attachments, vec![att]);
    }
}
