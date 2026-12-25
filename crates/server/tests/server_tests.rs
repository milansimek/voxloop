use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Request, StatusCode, header};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use http_body_util::BodyExt;
use p256::SecretKey;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tower::ServiceExt;
use voxloop_core::{
    API_PREFIX, ActiveSpeakerRequest, BrowserActionRequest, BrowserActionResponse,
    ClientDiagnosticRequest, CreateMessageRequest, CreateMessageResponse, DesktopMonitorInfo,
    DesktopWindowInfo, DeviceInfo,
    DictionaryEntry, DictionaryResponse, DispatchConfigResponse, DispatchMatchRequest,
    DispatchMatchResponse, DispatchSendRequest, DispatchSendResponse, DispatchWaitResponse,
    DndRequest, FRIENDLY_AGENT_NAMES, HarnessKind, MarkAllReadResponse, MessageLink, MessageMode,
    MessageStatus, OpenUrlRequest, OpenUrlResponse, PushSubscriptionRequest, RegisterDeviceRequest,
    RegisterSessionRequest, ReplyRequest, ReplyResponse, ReplyVia, RoutableSession,
    SentDispatchItem, ServerConfigInfo, SessionNicknameUpdate, SessionSource, SessionSpeedUpdate,
    SessionVoiceUpdate, SpeakerEnrollResponse, SpeakerProfileStatus, SpeakerVerifyResponse,
    StreamEvent, TranscribeResponse, TvPictureSettings, UpdateDictionaryRequest,
    UpdateDispatchConfigRequest, UpdateSpeakerSettingsRequest, UpdateVoiceConfigRequest,
    UploadAttachmentResponse, VoiceMessage,
    VoicePreviewRequest, VoicePreviewResponse, VoiceSpeedUpdate, VoicesCatalogResponse,
    WaitResponse, WindowActionRequest, WindowActionResponse, WindowActionResult,
    deterministic_friendly_name_for_peer,
};
use voxloop_server::config::{ServerConfig, TtsProviderKind};
use voxloop_server::push::{WebPushManager, encrypt_aes128gcm};
use voxloop_server::routes::build_router;
use voxloop_server::state::AppState;
use voxloop_server::store::{Store, StoredPushSubscription};
use voxloop_server::stt::{SttService, decode_audio_to_pcm16k, passes_speech_gate};
use voxloop_server::tts::{
    CompositeTtsProvider, SynthesizeOptions, TtsProvider, prepend_silence_to_audio,
};
use voxloop_server::tts::cloud::{
    DeepgramProvider, ElevenLabsProvider, FishAudioProvider, GoogleChirpProvider, GoogleTtsAuth,
    OpenAiCompatProvider,
};
use voxloop_server::tts::kokoro::{english_g2p_fallback, ipa_to_token_ids};

fn test_config(tmp: &TempDir, token: Option<&str>, tts_provider: TtsProviderKind) -> ServerConfig {
    ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        data_dir: tmp.path().to_path_buf(),
        web_dir: None,
        voice_previews_dir: None,
        token: token.map(str::to_string),
        tts_provider,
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
    }
}

fn sample_create_req(mode: MessageMode, text: &str) -> CreateMessageRequest {
    CreateMessageRequest {
        mode,
        agent_peer: "agent-alpha".to_string(),
        harness: HarnessKind::Claude,
        host: "dev-box".to_string(),
        project: "demo-repo".to_string(),
        session_title: Some("Main Session".to_string()),
        nickname: None,
        spoken_text: text.to_string(),
        lang: "en".to_string(),
        voice_id: None,
        speed: None,
        choices: vec!["Approve".to_string(), "Cancel".to_string()],
        links: Vec::new(),
        attachment_ids: Vec::new(),
    }
}

async fn read_json<T: serde::de::DeserializeOwned>(resp: axum::response::Response) -> T {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or_else(|e| {
        panic!(
            "failed to parse JSON ({e}): {}",
            String::from_utf8_lossy(&bytes)
        )
    })
}

// ---------------------------------------------------------------------------
// 1. SQLite WAL CRUD + LRU Audio Cache Eviction
// ---------------------------------------------------------------------------

#[test]
fn sqlite_crud_and_audio_cache_lru_eviction() {
    let tmp = TempDir::new().unwrap();
    let db_path = tmp.path().join("test.db");
    let audio_dir = tmp.path().join("audio");

    // Cap cache at 100 bytes to exercise deterministic LRU eviction
    let store = Store::open_with_cache_limit(&db_path, &audio_dir, 100).unwrap();

    // Message CRUD
    let msg = VoiceMessage {
        id: "msg-01TEST00000000000000000001".to_string(),
        mode: MessageMode::Ask,
        status: MessageStatus::Waiting,
        agent_peer: "agent-a".to_string(),
        harness: HarnessKind::Agy,
        host: "host-1".to_string(),
        project: "proj-1".to_string(),
        session_title: Some("Fix tests".to_string()),
        sender_nickname: None,
        spoken_text: "Ready to merge?".to_string(),
        lang: "en".to_string(),
        voice_id: "af_heart".to_string(),
        choices: vec!["Yes".to_string(), "No".to_string()],
        links: Vec::new(),
        attachments: Vec::new(),
        audio_hash: None,
        audio_url: None,
        duration_ms: None,
        intro_audio_url: Some("/api/v1/voice/audio/intro01.opus".to_string()),
        intro_duration_ms: Some(1250),
        reply_text: None,
        reply_via: None,
        reply_attachments: Vec::new(),
        created_at: Utc::now(),
        replied_at: None,
    };

    store.insert_message(&msg).unwrap();
    assert_eq!(store.count_waiting().unwrap(), 1);

    let fetched = store.get_message(&msg.id).unwrap().unwrap();
    assert_eq!(fetched.spoken_text, "Ready to merge?");
    assert_eq!(fetched.choices, vec!["Yes", "No"]);
    assert_eq!(
        fetched.intro_audio_url.as_deref(),
        Some("/api/v1/voice/audio/intro01.opus")
    );
    assert_eq!(fetched.intro_duration_ms, Some(1250));
    assert_eq!(fetched.audio_url, None);

    store
        .set_message_audio(&msg.id, "bodyhash01", "/api/v1/voice/audio/bodyhash01.opus", 1800)
        .unwrap();
    let with_audio = store.get_message(&msg.id).unwrap().unwrap();
    assert_eq!(with_audio.audio_hash.as_deref(), Some("bodyhash01"));
    assert_eq!(
        with_audio.audio_url.as_deref(),
        Some("/api/v1/voice/audio/bodyhash01.opus")
    );
    assert_eq!(with_audio.duration_ms, Some(1800));

    let waiting = store.list_messages(Some(MessageStatus::Waiting), 50).unwrap();
    assert_eq!(waiting.len(), 1);

    let replied = store
        .mark_replied(&msg.id, "Yes, merge it", ReplyVia::Voice, &[])
        .unwrap();
    assert_eq!(replied.status, MessageStatus::Replied);
    assert_eq!(replied.reply_text.as_deref(), Some("Yes, merge it"));
    assert_eq!(replied.reply_via, Some(ReplyVia::Voice));
    assert!(replied.replied_at.is_some());
    assert_eq!(store.count_waiting().unwrap(), 0);

    // LRU Audio Cache Eviction (cap = 100 bytes)
    let clip_a = vec![0xAAu8; 45];
    let clip_b = vec![0xBBu8; 45];
    let clip_c = vec![0xCCu8; 45];

    store
        .put_audio("aaaa", "audio/ogg;codecs=opus", &clip_a, 1000)
        .unwrap();
    std::thread::sleep(Duration::from_millis(5));
    store
        .put_audio("bbbb", "audio/ogg;codecs=opus", &clip_b, 1000)
        .unwrap();
    assert_eq!(store.audio_cache_total_bytes().unwrap(), 90);

    // Touch "aaaa" so "bbbb" becomes the least-recently-used entry
    std::thread::sleep(Duration::from_millis(5));
    let got_a = store.get_audio("aaaa").unwrap().unwrap();
    assert_eq!(got_a.bytes, clip_a);

    // Inserting "cccc" (45 bytes -> 135 > 100) must evict "bbbb" and keep "aaaa" + "cccc"
    std::thread::sleep(Duration::from_millis(5));
    store
        .put_audio("cccc", "audio/ogg;codecs=opus", &clip_c, 1000)
        .unwrap();

    assert_eq!(store.audio_cache_total_bytes().unwrap(), 90);
    assert!(store.get_audio("bbbb").unwrap().is_none());
    assert!(!audio_dir.join("bbbb.opus").exists());
    assert!(store.get_audio("aaaa").unwrap().is_some());
    assert!(store.get_audio("cccc").unwrap().is_some());

    // Push subscriptions & KV metadata
    store
        .upsert_push_subscription(&StoredPushSubscription {
            device_id: "phone-1".to_string(),
            endpoint: "https://push.example.test/sub/1".to_string(),
            p256dh: "pub".to_string(),
            auth_secret: "auth".to_string(),
        })
        .unwrap();
    assert_eq!(store.list_push_subscriptions().unwrap().len(), 1);
    store
        .delete_push_subscription("https://push.example.test/sub/1")
        .unwrap();
    assert!(store.list_push_subscriptions().unwrap().is_empty());

    store.set_kv("k1", "v1").unwrap();
    assert_eq!(store.get_kv("k1").unwrap().as_deref(), Some("v1"));
}

// ---------------------------------------------------------------------------
// 2. POST /messages -> GET /wait unblocking on POST /reply & POST /dismiss
// ---------------------------------------------------------------------------

#[tokio::test]
async fn post_message_wait_unblocks_on_reply_and_dismiss() {
    let tmp = TempDir::new().unwrap();
    // Use LocalKokoro without models downloaded to verify graceful tts_warning fallback
    let config = test_config(&tmp, None, TtsProviderKind::LocalKokoro);
    let state = AppState::from_config(config).unwrap();
    let app = build_router(state.clone());

    // Bind on ephemeral port so we can run concurrent HTTP requests cleanly
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let base = format!("http://{addr}{API_PREFIX}");
    let client = reqwest::Client::new();

    // Health + Config
    let health_resp = client.get(format!("{base}/health")).send().await.unwrap();
    assert_eq!(health_resp.status(), 200);
    let cfg: ServerConfigInfo = client
        .get(format!("{base}/config"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cfg.tts_provider, "local_kokoro");
    assert!(cfg.vapid_public_key.as_deref().unwrap_or("").len() > 40);

    // Subscribe to SSE before POST /messages to observe async TTS failure broadcast
    let mut sse_resp = client.get(format!("{base}/stream")).send().await.unwrap();
    assert_eq!(sse_resp.status(), 200);
    match next_sse_data_event(&mut sse_resp).await {
        StreamEvent::QueueSnapshot { .. } => {}
        other => panic!("expected QueueSnapshot, got: {other:?}"),
    }

    // Create message -> 201 immediately with audio_url=None; background Kokoro failure emits MessageAudioReady error
    let create_resp = client
        .post(format!("{base}/messages"))
        .json(&sample_create_req(MessageMode::Ask, "Deploy to staging?"))
        .send()
        .await
        .unwrap();
    assert_eq!(create_resp.status(), 201);
    let created: CreateMessageResponse = create_resp.json().await.unwrap();
    assert_eq!(created.message.status, MessageStatus::Waiting);
    assert!(created.message.audio_url.is_none());
    let msg_id = created.message.id.clone();

    match next_sse_data_event(&mut sse_resp).await {
        StreamEvent::MessageCreated { message, .. } => assert_eq!(message.id, msg_id),
        other => panic!("expected MessageCreated, got: {other:?}"),
    }
    match next_sse_data_event(&mut sse_resp).await {
        StreamEvent::MessageAudioReady {
            id,
            audio_url,
            duration_ms,
            error,
        } => {
            assert_eq!(id, msg_id);
            assert!(audio_url.is_none());
            assert!(duration_ms.is_none());
            assert!(error.is_some(), "expected TTS failure error on MessageAudioReady");
        }
        other => panic!("expected MessageAudioReady error, got: {other:?}"),
    }

    // Start /wait in background task
    let wait_client = client.clone();
    let wait_url = format!("{base}/messages/{msg_id}/wait?timeout=15");
    let wait_task = tokio::spawn(async move {
        let resp = wait_client.get(&wait_url).send().await.unwrap();
        assert_eq!(resp.status(), 200);
        resp.json::<WaitResponse>().await.unwrap()
    });

    // Give waiter a moment to subscribe, then send reply
    tokio::time::sleep(Duration::from_millis(60)).await;
    let reply_resp = client
        .post(format!("{base}/messages/{msg_id}/reply"))
        .json(&ReplyRequest {
            text: "Go ahead and deploy".to_string(),
            via: ReplyVia::Voice,
            device_id: Some("desktop-linux".to_string()),
            attachment_ids: Vec::new(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(reply_resp.status(), 200);
    let replied: ReplyResponse = reply_resp.json().await.unwrap();
    assert_eq!(replied.message.status, MessageStatus::Replied);

    // Waiter must unblock promptly with the reply
    let wait_result = tokio::time::timeout(Duration::from_secs(3), wait_task)
        .await
        .expect("waiter did not unblock in time")
        .unwrap();
    assert!(!wait_result.timed_out);
    assert_eq!(wait_result.status, MessageStatus::Replied);
    assert_eq!(wait_result.reply.as_deref(), Some("Go ahead and deploy"));
    assert_eq!(wait_result.via, Some(ReplyVia::Voice));

    // Calling /wait again AFTER reply already landed must return immediately without blocking
    let immediate: WaitResponse = client
        .get(format!("{base}/messages/{msg_id}/wait?timeout=30"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!immediate.timed_out);
    assert_eq!(immediate.status, MessageStatus::Replied);

    // Test timeout & dismiss on a second message
    let created2: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&sample_create_req(MessageMode::Ask, "Run nightly job?"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id2 = created2.message.id;

    // 100ms timeout returns timed_out=true
    let timed: WaitResponse = client
        .get(format!("{base}/messages/{id2}/wait?timeout=100ms"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(timed.timed_out);
    assert_eq!(timed.status, MessageStatus::Waiting);

    // Dismiss unblocks waiter
    let wait_client2 = client.clone();
    let wait_url2 = format!("{base}/messages/{id2}/wait?timeout=15");
    let wait_task2 = tokio::spawn(async move {
        wait_client2
            .get(&wait_url2)
            .send()
            .await
            .unwrap()
            .json::<WaitResponse>()
            .await
            .unwrap()
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    let dismiss_resp = client
        .post(format!("{base}/messages/{id2}/dismiss"))
        .send()
        .await
        .unwrap();
    assert_eq!(dismiss_resp.status(), 200);
    let wait_res2 = tokio::time::timeout(Duration::from_secs(3), wait_task2)
        .await
        .unwrap()
        .unwrap();
    assert!(!wait_res2.timed_out);
    assert_eq!(wait_res2.status, MessageStatus::Dismissed);
}

// ---------------------------------------------------------------------------
// 3. Bearer Auth + Sec-Fetch-Site Guard + Immutable Audio Headers
// ---------------------------------------------------------------------------

#[tokio::test]
async fn bearer_auth_sec_fetch_site_and_audio_cache_headers() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, Some("super-secret-token"), TtsProviderKind::None);
    let state = AppState::from_config(config).unwrap();

    // Seed an audio clip in cache to test GET /audio/{hash} and /audio/{hash}.opus
    state
        .store
        .put_audio("deadbeef1234", "audio/ogg;codecs=opus", b"OggS-fake-opus", 1200)
        .unwrap();

    let app = build_router(state);

    // 1. Missing Bearer token -> 401
    let req = Request::builder()
        .method("POST")
        .uri(format!("{API_PREFIX}/messages"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&sample_create_req(MessageMode::Ask, "Auth test")).unwrap(),
        ))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // 2. Wrong Bearer token -> 401
    let req = Request::builder()
        .method("POST")
        .uri(format!("{API_PREFIX}/messages"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, "Bearer wrong-token")
        .body(Body::from(
            serde_json::to_vec(&sample_create_req(MessageMode::Ask, "Auth test")).unwrap(),
        ))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // 3. Valid Bearer token -> 201
    let req = Request::builder()
        .method("POST")
        .uri(format!("{API_PREFIX}/messages"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, "Bearer super-secret-token")
        .body(Body::from(
            serde_json::to_vec(&sample_create_req(MessageMode::Ask, "Auth test")).unwrap(),
        ))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let created: CreateMessageResponse = read_json(resp).await;
    let id = created.message.id;

    // 4. Cross-site reply blocked -> 403
    let reply_body = serde_json::to_vec(&ReplyRequest {
        text: "evil csrf".to_string(),
        via: ReplyVia::Text,
        device_id: None,
        attachment_ids: Vec::new(),
    })
    .unwrap();
    let req = Request::builder()
        .method("POST")
        .uri(format!("{API_PREFIX}/messages/{id}/reply"))
        .header(header::CONTENT_TYPE, "application/json")
        .header("sec-fetch-site", "cross-site")
        .body(Body::from(reply_body.clone()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // 5. Same-origin reply succeeds -> 200
    let req = Request::builder()
        .method("POST")
        .uri(format!("{API_PREFIX}/messages/{id}/reply"))
        .header(header::CONTENT_TYPE, "application/json")
        .header("sec-fetch-site", "same-origin")
        .body(Body::from(reply_body))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // 6. Cross-site push subscribe blocked -> 403
    let sub_body = serde_json::to_vec(&PushSubscriptionRequest {
        device_id: "d1".to_string(),
        endpoint: "https://push.example.test/1".to_string(),
        p256dh: "abc".to_string(),
        auth_secret: "def".to_string(),
    })
    .unwrap();
    let req = Request::builder()
        .method("POST")
        .uri(format!("{API_PREFIX}/push/subscribe"))
        .header(header::CONTENT_TYPE, "application/json")
        .header("sec-fetch-site", "cross-site")
        .body(Body::from(sub_body))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // 7. Audio endpoint returns immutable Cache-Control for both /audio/{hash} and /audio/{hash}.opus
    for uri in [
        format!("{API_PREFIX}/audio/deadbeef1234"),
        format!("{API_PREFIX}/audio/deadbeef1234.opus"),
    ] {
        let req = Request::builder().uri(uri).body(Body::empty()).unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(header::CACHE_CONTROL)
                .unwrap()
                .to_str()
                .unwrap(),
            "public, max-age=31536000, immutable"
        );
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&bytes[..], b"OggS-fake-opus");
    }
}

// ---------------------------------------------------------------------------
// 4. Active Speaker Lease Handoff + DND + SSE Stream Snapshot
// ---------------------------------------------------------------------------

#[tokio::test]
async fn active_speaker_lease_handoff_dnd_and_sse_snapshot() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, None, TtsProviderKind::None);
    let state = AppState::from_config(config).unwrap();
    let app = build_router(state);

    // Register two devices
    for (id, label, platform) in [
        ("desktop-linux", "Linux Desktop", "linux"),
        ("phone-android", "Android Phone", "android"),
    ] {
        let req = Request::builder()
            .method("POST")
            .uri(format!("{API_PREFIX}/devices/register"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::to_vec(&RegisterDeviceRequest {
                    device_id: id.to_string(),
                    label: label.to_string(),
                    platform: platform.to_string(),
                    app_version: None,
                    version_code: None,
                })
                .unwrap(),
            ))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    // Claim active speaker on desktop-linux
    let req = Request::builder()
        .method("POST")
        .uri(format!("{API_PREFIX}/devices/active-speaker"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&ActiveSpeakerRequest {
                device_id: "desktop-linux".to_string(),
                label: None,
                platform: None,
            })
            .unwrap(),
        ))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let devices: Vec<DeviceInfo> = read_json(resp).await;
    assert_eq!(
        devices
            .iter()
            .filter(|d| d.is_active_speaker)
            .map(|d| d.device_id.as_str())
            .collect::<Vec<_>>(),
        vec!["desktop-linux"]
    );

    // Hand off active speaker to phone-android atomically
    let req = Request::builder()
        .method("POST")
        .uri(format!("{API_PREFIX}/devices/active-speaker"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&ActiveSpeakerRequest {
                device_id: "phone-android".to_string(),
                label: None,
                platform: None,
            })
            .unwrap(),
        ))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let devices: Vec<DeviceInfo> = read_json(resp).await;
    assert_eq!(
        devices
            .iter()
            .filter(|d| d.is_active_speaker)
            .map(|d| d.device_id.as_str())
            .collect::<Vec<_>>(),
        vec!["phone-android"]
    );

    // Toggle DND on desktop-linux
    let req = Request::builder()
        .method("POST")
        .uri(format!("{API_PREFIX}/devices/dnd"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&DndRequest {
                device_id: "desktop-linux".to_string(),
                enabled: true,
            })
            .unwrap(),
        ))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let dnd_dev: DeviceInfo = read_json(resp).await;
    assert!(dnd_dev.dnd_enabled);

    // Verify GET /stream sends QueueSnapshot with phone-android as active_speaker_device_id
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let mut resp = reqwest::Client::new()
        .get(format!("http://{addr}{API_PREFIX}/stream"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let first_chunk = tokio::time::timeout(Duration::from_secs(3), resp.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let text = String::from_utf8_lossy(&first_chunk);
    assert!(text.contains("\"type\":\"queue_snapshot\""), "got: {text}");
    assert!(
        text.contains("\"active_speaker_device_id\":\"phone-android\""),
        "got: {text}"
    );
}

// ---------------------------------------------------------------------------
// 5. All 4 Cloud TTS Adapters Against a Local Axum Mock Server
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct MockCapture {
    entries: Arc<Mutex<Vec<(String, HashMap<String, String>, Value)>>>,
}

#[tokio::test]
async fn cloud_tts_adapters_match_provider_contracts() {
    let capture = MockCapture::default();

    let mock_app = Router::new()
        .route(
            "/v1/tts",
            post(
                |State(cap): State<MockCapture>,
                 headers: HeaderMap,
                 Json(body): Json<Value>| async move {
                    let mut h = HashMap::new();
                    if let Some(v) = headers.get(header::AUTHORIZATION) {
                        h.insert("authorization".to_string(), v.to_str().unwrap().to_string());
                    }
                    if let Some(v) = headers.get("model") {
                        h.insert("model".to_string(), v.to_str().unwrap().to_string());
                    }
                    cap.entries.lock().unwrap().push(("fish".to_string(), h, body));
                    ([(header::CONTENT_TYPE, "audio/ogg;codecs=opus")], b"FISH-OPUS".as_slice())
                },
            ),
        )
        .route(
            "/v1/speak",
            post(
                |State(cap): State<MockCapture>,
                 headers: HeaderMap,
                 Query(q): Query<HashMap<String, String>>,
                 Json(body): Json<Value>| async move {
                    let mut h = q;
                    if let Some(v) = headers.get(header::AUTHORIZATION) {
                        h.insert("authorization".to_string(), v.to_str().unwrap().to_string());
                    }
                    cap.entries
                        .lock()
                        .unwrap()
                        .push(("deepgram".to_string(), h, body));
                    ([(header::CONTENT_TYPE, "audio/ogg;codecs=opus")], b"DG-OPUS".as_slice())
                },
            ),
        )
        .route(
            "/v1/audio/speech",
            post(
                |State(cap): State<MockCapture>,
                 headers: HeaderMap,
                 Json(body): Json<Value>| async move {
                    let mut h = HashMap::new();
                    if let Some(v) = headers.get(header::AUTHORIZATION) {
                        h.insert("authorization".to_string(), v.to_str().unwrap().to_string());
                    }
                    cap.entries
                        .lock()
                        .unwrap()
                        .push(("openai".to_string(), h, body));
                    ([(header::CONTENT_TYPE, "audio/ogg;codecs=opus")], b"OAI-OPUS".as_slice())
                },
            ),
        )
        .route(
            "/v1/text-to-speech/{voice_id}",
            post(
                |State(cap): State<MockCapture>,
                 Path(voice_id): Path<String>,
                 Query(q): Query<HashMap<String, String>>,
                 headers: HeaderMap,
                 Json(body): Json<Value>| async move {
                    let mut h = q;
                    h.insert("voice_id".to_string(), voice_id);
                    if let Some(v) = headers.get("xi-api-key") {
                        h.insert("xi-api-key".to_string(), v.to_str().unwrap().to_string());
                    }
                    cap.entries
                        .lock()
                        .unwrap()
                        .push(("elevenlabs".to_string(), h, body));
                    ([(header::CONTENT_TYPE, "audio/ogg;codecs=opus")], b"EL-OPUS".as_slice())
                },
            ),
        )
        .with_state(capture.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, mock_app).await.unwrap();
    });
    let base_url = format!("http://{addr}");

    // 1. Fish Audio
    let fish = FishAudioProvider::new(&base_url, "fish-key", Some("fish-voice-1".into()), "s3-pro");
    let out = fish
        .synthesize("Build succeeded.", "af_heart", "en", SynthesizeOptions::default())
        .await
        .unwrap();
    assert_eq!(out.bytes, b"FISH-OPUS");
    assert_eq!(out.content_type, "audio/ogg;codecs=opus");

    // 2. Deepgram Aura-2
    let dg = DeepgramProvider::new(&base_url, "dg-key", "aura-2-thalia-en");
    let out = dg
        .synthesize("Tests passed.", "af_heart", "en", SynthesizeOptions::default())
        .await
        .unwrap();
    assert_eq!(out.bytes, b"DG-OPUS");

    // 3. OpenAI-compatible (default + explicit pause_preset)
    let oai = OpenAiCompatProvider::new(
        &base_url,
        Some("oai-key".into()),
        "hexgrad/Kokoro-82M",
        None,
    );
    let out = oai
        .synthesize("Ready to ship.", "bm_george", "en", SynthesizeOptions::default())
        .await
        .unwrap();
    assert_eq!(out.bytes, b"OAI-OPUS");
    let out_paused = oai
        .synthesize(
            "First sentence. Second sentence.",
            "bm_george",
            "en",
            SynthesizeOptions {
                speed: 1.0,
                pause_preset: Some("studio"),
            },
        )
        .await
        .unwrap();
    assert_eq!(out_paused.bytes, b"OAI-OPUS");

    // 4. ElevenLabs
    let el = ElevenLabsProvider::new(&base_url, "el-key", "eleven_flash_v2_5", "voice-abc");
    let out = el
        .synthesize("Approve release?", "af_heart", "en", SynthesizeOptions::default())
        .await
        .unwrap();
    assert_eq!(out.bytes, b"EL-OPUS");

    // Verify all 5 captured wire requests
    let entries = capture.entries.lock().unwrap();
    assert_eq!(entries.len(), 5);

    // Fish assertions
    assert_eq!(entries[0].0, "fish");
    assert_eq!(entries[0].1.get("authorization").unwrap(), "Bearer fish-key");
    assert_eq!(entries[0].1.get("model").unwrap(), "s3-pro");
    assert_eq!(
        entries[0].2,
        json!({"text": "Build succeeded.", "format": "opus", "reference_id": "fish-voice-1"})
    );

    // Deepgram assertions
    assert_eq!(entries[1].0, "deepgram");
    assert_eq!(entries[1].1.get("authorization").unwrap(), "Token dg-key");
    assert_eq!(entries[1].1.get("model").unwrap(), "aura-2-thalia-en");
    assert_eq!(entries[1].1.get("encoding").unwrap(), "opus");
    assert_eq!(entries[1].1.get("container").unwrap(), "ogg");
    assert_eq!(entries[1].2, json!({"text": "Tests passed."}));

    // OpenAI-compat assertions (default + explicit pause_preset)
    assert_eq!(entries[2].0, "openai");
    assert_eq!(entries[2].1.get("authorization").unwrap(), "Bearer oai-key");
    assert_eq!(
        entries[2].2,
        json!({
            "model": "hexgrad/Kokoro-82M",
            "input": "Ready to ship.",
            "voice": "bm_george",
            "response_format": "opus"
        })
    );
    assert_eq!(entries[3].0, "openai");
    assert_eq!(
        entries[3].2,
        json!({
            "model": "hexgrad/Kokoro-82M",
            "input": "First sentence. Second sentence.",
            "voice": "bm_george",
            "response_format": "opus",
            "pause_preset": "studio"
        })
    );

    // ElevenLabs assertions
    assert_eq!(entries[4].0, "elevenlabs");
    assert_eq!(entries[4].1.get("xi-api-key").unwrap(), "el-key");
    assert_eq!(entries[4].1.get("voice_id").unwrap(), "voice-abc");
    assert_eq!(entries[4].1.get("output_format").unwrap(), "opus_48000_64");
    assert_eq!(
        entries[4].2,
        json!({"text": "Approve release?", "model_id": "eleven_flash_v2_5"})
    );
}

// ---------------------------------------------------------------------------
// 6. Web Push VAPID Persistence + RFC 8291 Encryption + STT Gate + Kokoro G2P
// ---------------------------------------------------------------------------

#[test]
fn vapid_key_persists_and_rfc8291_encrypts_payload() {
    let tmp = TempDir::new().unwrap();
    let store = Store::open(&tmp.path().join("push.db"), &tmp.path().join("audio")).unwrap();

    let push1 = WebPushManager::load_or_generate(&store, "mailto:test@example.com".into()).unwrap();
    let push2 = WebPushManager::load_or_generate(&store, "mailto:test@example.com".into()).unwrap();
    assert_eq!(push1.public_key_b64(), push2.public_key_b64());

    let auth = push1
        .build_vapid_authorization("https://push.example.test")
        .unwrap();
    assert!(auth.starts_with("vapid t="));
    assert!(auth.contains(&format!(", k={}", push1.public_key_b64())));

    // Generate synthetic subscriber keys and verify RFC 8291 aes128gcm framing
    let mut raw_sk = [0u8; 32];
    raw_sk[31] = 7;
    let ua_sk = SecretKey::from_slice(&raw_sk).unwrap();
    let ua_pub_b64 = URL_SAFE_NO_PAD.encode(ua_sk.public_key().to_encoded_point(false).as_bytes());
    let ua_auth_b64 = URL_SAFE_NO_PAD.encode([0x42u8; 16]);

    let body = encrypt_aes128gcm(b"{\"id\":\"msg-1\"}", &ua_pub_b64, &ua_auth_b64).unwrap();
    // Header: salt(16) + rs(4) + idlen(1) + keyid(65) = 86 bytes, followed by ciphertext + 16-byte GCM tag
    assert!(body.len() > 86 + 16);
    assert_eq!(&body[16..20], &4096u32.to_be_bytes());
    assert_eq!(body[20], 65);
    assert_eq!(body[21], 0x04); // uncompressed P-256 point prefix
}

#[tokio::test]
async fn transcribe_silence_gate_and_kokoro_g2p_and_static_pwa_fallback() {
    // 1. Speech gate unit checks
    let short_loud = vec![0.5f32; 1600]; // 100 ms (< 350 ms)
    assert!(!passes_speech_gate(&short_loud));

    let long_silent = vec![0.0005f32; 16_000]; // 1000 ms, RMS < 0.003
    assert!(!passes_speech_gate(&long_silent));

    let long_speech = vec![0.05f32; 16_000]; // 1000 ms, RMS = 0.05
    assert!(passes_speech_gate(&long_speech));

    // 2. Kokoro pure-Rust G2P fallback produces valid token IDs
    let ipa = english_g2p_fallback("All tests passed, ready to deploy to staging?");
    let ids = ipa_to_token_ids(&ipa);
    assert!(ids.len() > 15, "expected non-trivial token sequence, got {ids:?}");

    // 3. /transcribe rejects silent WAV via ffmpeg -> 200 with empty text (even without Parakeet models)
    let tmp = TempDir::new().unwrap();
    let web_dir = tmp.path().join("web-dist");
    std::fs::create_dir_all(&web_dir).unwrap();
    std::fs::write(web_dir.join("index.html"), "<!doctype html><title>VoxLoop</title>").unwrap();

    let mut config = test_config(&tmp, None, TtsProviderKind::None);
    config.web_dir = Some(PathBuf::from(&web_dir));
    let state = AppState::from_config(config).unwrap();
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    // Build a valid 500ms 16kHz mono silent WAV file
    let wav_bytes = make_silent_wav_16k(8000);
    let form = reqwest::multipart::Form::new().part(
        "audio",
        reqwest::multipart::Part::bytes(wav_bytes)
            .file_name("clip.wav")
            .mime_str("audio/wav")
            .unwrap(),
    );

    let resp = reqwest::Client::new()
        .post(format!("http://{addr}{API_PREFIX}/transcribe"))
        .multipart(form)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let tr: TranscribeResponse = resp.json().await.unwrap();
    assert_eq!(tr.text, "");
    assert_eq!(tr.inference_ms, 0);
    assert!(tr.duration_ms >= 450);

    // 4. Static PWA SPA fallback serves index.html on client-side route
    let spa_resp = reqwest::Client::new()
        .get(format!("http://{addr}/settings"))
        .send()
        .await
        .unwrap();
    assert_eq!(spa_resp.status(), 200);
    let html = spa_resp.text().await.unwrap();
    assert!(html.contains("VoxLoop"));
}

fn make_silent_wav_16k(num_samples: u32) -> Vec<u8> {
    let data_len = num_samples * 2;
    let riff_len = 36 + data_len;
    let mut out = Vec::with_capacity((44 + data_len) as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_len.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&16_000u32.to_le_bytes()); // sample rate
    out.extend_from_slice(&32_000u32.to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.resize((44 + data_len) as usize, 0);
    out
}

// ---------------------------------------------------------------------------
// 7. Standalone Outbound Voice Dispatch: Register -> Match -> Send -> Wait
// ---------------------------------------------------------------------------

#[tokio::test]
async fn outbound_dispatch_register_match_send_wakes_session_waiter() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, Some("dispatch-secret"), TtsProviderKind::None);
    let state = AppState::from_config(config)
        .unwrap()
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let base = format!("http://{addr}{API_PREFIX}");
    let client = reqwest::Client::new();

    // 1. Registering without Bearer token fails with 401
    let unauth = client
        .post(format!("{base}/sessions/register"))
        .json(&RegisterSessionRequest {
            peer: "agy-voxloop-c658".to_string(),
            harness: HarnessKind::Agy,
            host: "worker-1".to_string(),
            project: "voxloop".to_string(),
            title: Some("VoxLoop Architecture".to_string()),
            nickname: None,
            listening: true,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), 401);

    // 2. Register two standalone sessions with Bearer token
    for req in [
        RegisterSessionRequest {
            peer: "agy-voxloop-c658".to_string(),
            harness: HarnessKind::Agy,
            host: "worker-1".to_string(),
            project: "voxloop".to_string(),
            title: Some("VoxLoop Architecture".to_string()),
            nickname: None,
            listening: true,
        },
        RegisterSessionRequest {
            peer: "claude-mobile-designer-fcc3".to_string(),
            harness: HarnessKind::Claude,
            host: "worker-2".to_string(),
            project: "mobile-designer".to_string(),
            title: Some("Mobile designer 3D".to_string()),
            nickname: None,
            listening: false,
        },
    ] {
        let resp = client
            .post(format!("{base}/sessions/register"))
            .header(header::AUTHORIZATION, "Bearer dispatch-secret")
            .json(&req)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let registered: RoutableSession = resp.json().await.unwrap();
        assert_eq!(registered.peer, req.peer);
        assert_eq!(registered.source, SessionSource::Voxloop);
    }

    // 3. GET /sessions returns both standalone sessions
    let sessions: Vec<RoutableSession> = client
        .get(format!("{base}/sessions"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sessions.len(), 2);

    // 4. POST /dispatch/match rejects cross-site browser requests with 403
    let csrf_resp = client
        .post(format!("{base}/dispatch/match"))
        .header("sec-fetch-site", "cross-site")
        .json(&DispatchMatchRequest {
            transcript: "VoxLoop, add a retry button".to_string(),
            active_notify_peer: None,
            active_notify_age_secs: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(csrf_resp.status(), 403);

    // 5. POST /dispatch/match routes natural spoken commands cleanly
    let matched: DispatchMatchResponse = client
        .post(format!("{base}/dispatch/match"))
        .header("sec-fetch-site", "same-origin")
        .json(&DispatchMatchRequest {
            transcript: "Send this to the mobile designer session: fix header padding".to_string(),
            active_notify_peer: None,
            active_notify_age_secs: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        matched.matched.as_ref().unwrap().session.peer,
        "claude-mobile-designer-fcc3"
    );
    assert_eq!(matched.cleaned_body, "fix header padding");
    assert_eq!(
        matched.address_phrase.as_deref(),
        Some("the mobile designer session")
    );

    // 6. GET /sessions/{peer}/wait requires Bearer auth
    let unauth_wait = client
        .get(format!("{base}/sessions/agy-voxloop-c658/wait?timeout=5"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_wait.status(), 401);

    // 7. Start GET /sessions/{peer}/wait in background and wake it with POST /dispatch/send
    let wait_client = client.clone();
    let wait_url = format!("{base}/sessions/agy-voxloop-c658/wait?timeout=15");
    let wait_task = tokio::spawn(async move {
        let resp = wait_client
            .get(&wait_url)
            .header(header::AUTHORIZATION, "Bearer dispatch-secret")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        resp.json::<DispatchWaitResponse>().await.unwrap()
    });

    tokio::time::sleep(Duration::from_millis(60)).await;

    let send_resp = client
        .post(format!("{base}/dispatch/send"))
        .header("sec-fetch-site", "same-origin")
        .json(&DispatchSendRequest {
            peer: "agy-voxloop-c658".to_string(),
            source: SessionSource::Voxloop,
            text: "add a retry button".to_string(),
            device_id: Some("phone-android".to_string()),
            attachment_ids: Vec::new(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(send_resp.status(), 200);
    let sent: DispatchSendResponse = send_resp.json().await.unwrap();
    assert!(sent.id.starts_with("disp-"));
    assert_eq!(sent.peer, "agy-voxloop-c658");
    assert_eq!(sent.source, SessionSource::Voxloop);
    assert!(sent.recipient_listening);

    let waited = tokio::time::timeout(Duration::from_secs(3), wait_task)
        .await
        .expect("session waiter did not wake in time")
        .unwrap();
    assert!(!waited.timed_out);
    assert_eq!(waited.peer, "agy-voxloop-c658");
    assert_eq!(waited.dispatches.len(), 1);
    assert_eq!(waited.dispatches[0].id, sent.id);
    assert_eq!(waited.dispatches[0].text, "add a retry button");
    assert_eq!(
        waited.dispatches[0].from_device.as_deref(),
        Some("phone-android")
    );

    // 8. A second wait sees no duplicate delivery and times out cleanly
    let second_wait: DispatchWaitResponse = client
        .get(format!("{base}/sessions/agy-voxloop-c658/wait?timeout=80ms"))
        .header(header::AUTHORIZATION, "Bearer dispatch-secret")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(second_wait.timed_out);
    assert!(second_wait.dispatches.is_empty());

    // 9. Dispatch sent BEFORE a waiter connects is queued and drained immediately on /wait
    let queued_send: DispatchSendResponse = client
        .post(format!("{base}/dispatch/send"))
        .json(&DispatchSendRequest {
            peer: "claude-mobile-designer-fcc3".to_string(),
            source: SessionSource::Voxloop,
            text: "fix header padding".to_string(),
            device_id: None,
            attachment_ids: Vec::new(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!queued_send.recipient_listening);

    let drained: DispatchWaitResponse = client
        .get(format!(
            "{base}/sessions/claude-mobile-designer-fcc3/wait?timeout=5"
        ))
        .header(header::AUTHORIZATION, "Bearer dispatch-secret")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!drained.timed_out);
    assert_eq!(drained.dispatches.len(), 1);
    assert_eq!(drained.dispatches[0].text, "fix header padding");
}

#[tokio::test]
async fn replying_to_notify_message_forwards_dispatch_to_agent_peer() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, Some("notify-secret"), TtsProviderKind::None);
    let mut state = AppState::from_config(config).unwrap();
    state.enable_agent_bus = false;
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    // 1. Agent posts a notify message
    let created: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .header(header::AUTHORIZATION, "Bearer notify-secret")
        .json(&CreateMessageRequest {
            mode: MessageMode::Notify,
            agent_peer: "agy-voxloop-c658".to_string(),
            harness: HarnessKind::Agy,
            host: "dev-box".to_string(),
            project: "voxloop".to_string(),
            session_title: Some("VoxLoop".to_string()),
            nickname: None,
            spoken_text: "Build started for zero point one point five.".to_string(),
            lang: "en".to_string(),
            voice_id: None,
            speed: None,
            choices: Vec::new(),
            links: Vec::new(),
            attachment_ids: Vec::new(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // 2. Human replies to the notify card
    let reply_resp = client
        .post(format!("{base}/messages/{}/reply", created.message.id))
        .header("sec-fetch-site", "same-origin")
        .json(&ReplyRequest {
            text: "Also include floating window mode".to_string(),
            via: ReplyVia::Voice,
            device_id: Some("linux-desktop".to_string()),
            attachment_ids: Vec::new(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(reply_resp.status(), 200);
    let replied: ReplyResponse = reply_resp.json().await.unwrap();
    assert_eq!(replied.message.status, MessageStatus::Replied);

    // 3. Agent's dispatch wait receives the forwarded reply immediately
    let drained: DispatchWaitResponse = client
        .get(format!("{base}/sessions/agy-voxloop-c658/wait?timeout=5"))
        .header(header::AUTHORIZATION, "Bearer notify-secret")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!drained.timed_out);
    assert_eq!(drained.dispatches.len(), 1);
    assert!(
        drained.dispatches[0]
            .text
            .contains("Also include floating window mode"),
        "unexpected dispatch text: {}",
        drained.dispatches[0].text
    );
    assert_eq!(
        drained.dispatches[0].from_device.as_deref(),
        Some("linux-desktop")
    );
}

// ---------------------------------------------------------------------------
// 8. Voice Control API: GET /voices, PUT /voices/config, POST /voices/preview
// ---------------------------------------------------------------------------

#[tokio::test]
async fn voice_control_catalog_config_persistence_and_preview_cache() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let synth_calls = Arc::new(AtomicUsize::new(0));
    let synth_calls_clone = Arc::clone(&synth_calls);

    let mock_tts = Router::new()
        .route(
            "/v1/audio/voices",
            get(|| async {
                Json(json!({
                    "voices": [
                        {
                            "id": "nova_warm",
                            "label": "Nova Warm",
                            "description": "Warm, clear studio voice",
                            "accent": "American",
                            "gender": "Female",
                            "tempo": 1.05
                        },
                        {
                            "name": "atlas_deep",
                            "label": "Atlas",
                            "description": "Calm baritone announcer",
                            "accent": "British",
                            "gender": "Male"
                        }
                    ]
                }))
            }),
        )
        .route(
            "/v1/audio/speech",
            post(move || {
                let counter = Arc::clone(&synth_calls_clone);
                async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    (
                        [(header::CONTENT_TYPE, "audio/ogg;codecs=opus")],
                        b"OggS-mock-preview-audio".as_slice(),
                    )
                }
            }),
        );

    let tts_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tts_addr = tts_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(tts_listener, mock_tts).await.unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let mut config = test_config(&tmp, None, TtsProviderKind::OpenaiCompat);
    config.default_voice = Some("nova_warm".to_string());
    config.intro_voice = Some("atlas_deep".to_string());

    let store = Store::open(&config.db_path(), &config.audio_dir()).unwrap();
    let tts: Arc<dyn TtsProvider> = Arc::new(OpenAiCompatProvider::new(
        format!("http://{tts_addr}"),
        None,
        "mock-qwen3-tts",
        Some("nova_warm".to_string()),
    ));
    let stt = Arc::new(SttService::new(&config));
    let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone()).unwrap();
    let state = AppState::with_components(config, store, Some(tts), stt, push)
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    // 1. GET /voices fetches presets from OpenAI-compat /v1/audio/voices and reports active config
    let catalog: VoicesCatalogResponse = client
        .get(format!("{base}/voices"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(catalog.tts_provider, "openai_compat");
    assert_eq!(catalog.default_voice.as_deref(), Some("nova_warm"));
    assert_eq!(catalog.intro_voice.as_deref(), Some("atlas_deep"));
    assert_eq!(catalog.voices.len(), 2);
    assert_eq!(catalog.voices[0].id, "nova_warm");
    assert_eq!(catalog.voices[0].tempo, Some(1.05));
    assert_eq!(catalog.voices[1].id, "atlas_deep");

    // 2. PUT /voices/config blocks cross-site browser requests with 403
    let csrf_resp = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "cross-site")
        .json(&UpdateVoiceConfigRequest {
            default_voice: Some("atlas_deep".to_string()),
            intro_voice: None,
            voice_speed: None,
            model_id: None,
            session_voice: None,
            session_speed: None,
            pause_preset: None,
            preferred_voice_provider: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(csrf_resp.status(), 403);

    // 3. PUT /voices/config updates main + intro voice and persists in SQLite
    let updated: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            default_voice: Some("atlas_deep".to_string()),
            intro_voice: Some("nova_warm".to_string()),
            voice_speed: None,
            model_id: None,
            session_voice: None,
            session_speed: None,
            pause_preset: None,
            preferred_voice_provider: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated.default_voice.as_deref(), Some("atlas_deep"));
    assert_eq!(updated.intro_voice.as_deref(), Some("nova_warm"));

    // 4. Disable intro voice via "none" and reset default voice to "auto" (per-agent)
    let disabled: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            default_voice: Some("auto".to_string()),
            intro_voice: Some("none".to_string()),
            voice_speed: None,
            model_id: None,
            session_voice: None,
            session_speed: None,
            pause_preset: None,
            preferred_voice_provider: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(disabled.default_voice, None);
    assert_eq!(disabled.intro_voice, None);

    // Re-set default_voice and verify POST /messages uses the live persisted setting
    let _: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .json(&UpdateVoiceConfigRequest {
            default_voice: Some("atlas_deep".to_string()),
            intro_voice: None,
            voice_speed: None,
            model_id: None,
            session_voice: None,
            session_speed: None,
            pause_preset: None,
            preferred_voice_provider: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let created: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&sample_create_req(MessageMode::Notify, "Persisted voice check."))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(created.message.voice_id, "atlas_deep");

    // Wait for background body synthesis to complete before counting preview TTS calls
    let _ = wait_for_message_audio(&client, &base, &created.message.id).await;

    // 5. POST /voices/preview synthesizes on first call (cached: false) and serves cache on second (cached: true)
    let calls_before_preview = synth_calls.load(Ordering::SeqCst);
    let preview_req = VoicePreviewRequest {
        voice_id: "nova_warm".to_string(),
        text: Some("Preview check for Nova Warm.".to_string()),
        model_id: None,
        pause_preset: None,
        speed: None,
    };

    let first: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&preview_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(first.voice_id, "nova_warm");
    assert!(!first.cached);
    assert!(first.audio_url.starts_with(&format!("{API_PREFIX}/audio/")));
    assert_eq!(synth_calls.load(Ordering::SeqCst), calls_before_preview + 1);

    let second: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&preview_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(second.voice_id, "nova_warm");
    assert!(second.cached);
    assert_eq!(second.audio_url, first.audio_url);
    assert_eq!(synth_calls.load(Ordering::SeqCst), calls_before_preview + 1);

    // Verify preview audio URL serves the cached audio bytes
    let audio_resp = client
        .get(format!("http://{addr}{}", first.audio_url))
        .send()
        .await
        .unwrap();
    assert_eq!(audio_resp.status(), 200);
    assert_eq!(audio_resp.bytes().await.unwrap().as_ref(), b"OggS-mock-preview-audio");
}

// ---------------------------------------------------------------------------
// 9. Bluetooth Silent Lead-In + Parallel Intro Playback
// ---------------------------------------------------------------------------

async fn wait_for_message_audio(
    client: &reqwest::Client,
    base: &str,
    id: &str,
) -> VoiceMessage {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    loop {
        let msg: VoiceMessage = client
            .get(format!("{base}/messages/{id}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if msg.audio_url.is_some() {
            return msg;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for background body audio on message {id}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn bluetooth_lead_in_and_new_message_intro_announcement() {

    // 1. Direct ffmpeg helper checks with real 100ms WAV input
    let sample_wav = make_silent_wav_16k(1600);
    let passthrough = prepend_silence_to_audio(&sample_wav, 0).await.unwrap();
    assert_eq!(passthrough, sample_wav);

    let padded = prepend_silence_to_audio(&sample_wav, 500).await.unwrap();
    assert!(padded.starts_with(b"OggS"), "expected Ogg/Opus header");

    // 2. End-to-end POST /messages with intro enabled + 500 ms lead-in
    let captured_inputs: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let captured_clone = Arc::clone(&captured_inputs);
    let wav_response = Arc::new(make_silent_wav_16k(3200)); // 200ms WAV
    let wav_clone = Arc::clone(&wav_response);

    let mock_tts = Router::new().route(
        "/v1/audio/speech",
        post(move |Json(body): Json<Value>| {
            let log = Arc::clone(&captured_clone);
            let bytes = Arc::clone(&wav_clone);
            async move {
                let voice = body["voice"].as_str().unwrap_or("").to_string();
                let input = body["input"].as_str().unwrap_or("").to_string();
                log.lock().unwrap().push((voice, input));
                ([(header::CONTENT_TYPE, "audio/wav")], bytes.as_ref().clone())
            }
        }),
    );

    let tts_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tts_addr = tts_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(tts_listener, mock_tts).await.unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let mut config = test_config(&tmp, None, TtsProviderKind::OpenaiCompat);
    config.default_voice = Some("nova_warm".to_string());
    config.intro_voice = Some("atlas_deep".to_string());
    config.lead_in_ms = 500;

    let store = Store::open(&config.db_path(), &config.audio_dir()).unwrap();
    let tts: Arc<dyn TtsProvider> = Arc::new(OpenAiCompatProvider::new(
        format!("http://{tts_addr}"),
        None,
        "mock-tts",
        Some("nova_warm".to_string()),
    ));
    let stt = Arc::new(SttService::new(&config));
    let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone()).unwrap();
    let state = AppState::with_components(config, store, Some(tts), stt, push)
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    let created: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&sample_create_req(MessageMode::Notify, "Build complete."))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Intro clip is ready immediately with 500ms lead-in baked in; uncached body synthesizes in background
    let intro_url = created.message.intro_audio_url.as_deref().unwrap();
    assert!(created.message.audio_url.is_none());
    // "New message from Main Session." = 5 words * 400ms + 500ms lead-in
    assert_eq!(created.message.intro_duration_ms, Some(2000 + 500));

    let intro_bytes = client
        .get(format!("http://{addr}{intro_url}"))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert!(intro_bytes.starts_with(b"OggS"));

    let ready_msg = wait_for_message_audio(&client, &base, &created.message.id).await;
    // Body has NO extra lead-in when intro already handles it ("Build complete." = 2 words * 400ms)
    assert_eq!(ready_msg.duration_ms, Some(800));
    let body_url = ready_msg.audio_url.as_deref().unwrap();
    let body_bytes = client
        .get(format!("http://{addr}{body_url}"))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert!(!body_bytes.is_empty());

    // Verify intro announcement text uses "New message from <sender>."
    {
        let calls = captured_inputs.lock().unwrap();
        assert_eq!(calls.len(), 2, "expected intro + body TTS calls: {calls:?}");
        assert!(
            calls.iter().any(|(v, t)| v == "atlas_deep" && t == "New message from Main Session."),
            "expected 'New message from Main Session.' intro call, got: {calls:?}"
        );
        assert!(
            calls.iter().any(|(v, t)| v == "nova_warm" && t == "Build complete."),
            "expected body TTS call, got: {calls:?}"
        );
    }

    // 3. Disable intro and verify body-only path prepends 500ms lead-in and caches it
    let _: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .json(&UpdateVoiceConfigRequest {
            default_voice: None,
            intro_voice: Some("none".to_string()),
            voice_speed: None,
            model_id: None,
            session_voice: None,
            session_speed: None,
            pause_preset: None,
            preferred_voice_provider: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let created_no_intro: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&sample_create_req(MessageMode::Notify, "Tests green."))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(created_no_intro.message.intro_audio_url.is_none());
    assert!(created_no_intro.message.audio_url.is_none());

    let ready_no_intro = wait_for_message_audio(&client, &base, &created_no_intro.message.id).await;
    let audio_url2 = ready_no_intro.audio_url.as_deref().unwrap();
    let audio_bytes2 = client
        .get(format!("http://{addr}{audio_url2}"))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert!(audio_bytes2.starts_with(b"OggS"));
    assert_eq!(
        ready_no_intro.duration_ms,
        Some(800 + 500) // 2 words * 400ms + 500ms lead-in
    );
}

// ---------------------------------------------------------------------------
// 10. Sent Dispatch History, Live Delivery SSE Events, and Schema Migration
// ---------------------------------------------------------------------------

async fn next_sse_data_event(resp: &mut reqwest::Response) -> StreamEvent {
    let mut buf = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    loop {
        if let Some(pos) = buf.find("\n\n") {
            let block = buf[..pos].to_string();
            buf.drain(..pos + 2);
            let mut data_lines = Vec::new();
            for line in block.lines() {
                if let Some(rest) = line.strip_prefix("data:") {
                    data_lines.push(rest.trim_start());
                }
            }
            if !data_lines.is_empty() {
                let payload = data_lines.join("\n");
                if let Ok(evt) = serde_json::from_str::<StreamEvent>(&payload) {
                    return evt;
                }
            }
            continue;
        }
        let chunk = tokio::time::timeout_at(deadline, resp.chunk())
            .await
            .expect("timed out waiting for SSE event")
            .unwrap()
            .expect("SSE stream ended unexpectedly");
        buf.push_str(&String::from_utf8_lossy(&chunk));
    }
}

#[tokio::test]
async fn sent_dispatch_history_live_delivery_sse_and_schema_migration() {
    // 1. Verify idempotent ALTER TABLE migration on a pre-existing dispatches schema
    let mig_tmp = TempDir::new().unwrap();
    let mig_db = mig_tmp.path().join("legacy.db");
    {
        let conn = rusqlite::Connection::open(&mig_db).unwrap();
        conn.execute_batch(
            "CREATE TABLE dispatches (
                id TEXT PRIMARY KEY,
                peer TEXT NOT NULL,
                text TEXT NOT NULL,
                from_device TEXT,
                created_at INTEGER NOT NULL,
                delivered_at INTEGER
            );
            INSERT INTO dispatches (id, peer, text, from_device, created_at, delivered_at)
            VALUES ('disp-old-1', 'agy-old-1', 'Old queued item', NULL, 1700000000000, NULL);",
        )
        .unwrap();
    }
    let mig_store = Store::open(&mig_db, &mig_tmp.path().join("audio")).unwrap();
    let migrated_list = mig_store.list_recent_dispatches(10).unwrap();
    assert_eq!(migrated_list.len(), 1);
    assert_eq!(migrated_list[0].id, "disp-old-1");
    assert_eq!(migrated_list[0].source, SessionSource::Voxloop);
    assert!(!migrated_list[0].delivered);
    assert_eq!(migrated_list[0].project, None);
    assert_eq!(migrated_list[0].title, None);

    // AgentBus row with already_delivered=true must NOT be drained by drain_undelivered_dispatches
    let bus_item = mig_store
        .insert_dispatch(
            Some("bus-99"),
            "agy-old-1",
            SessionSource::AgentBus,
            Some("demo-app"),
            Some("Bus Session"),
            "Check metrics",
            Some("phone-1"),
            true,
            &[],
        )
        .unwrap();
    assert_eq!(bus_item.id, "bus-99");
    assert!(bus_item.delivered);
    assert!(bus_item.delivered_at.is_some());

    let drained_old = mig_store.drain_undelivered_dispatches("agy-old-1").unwrap();
    assert_eq!(drained_old.len(), 1);
    assert_eq!(drained_old[0].id, "disp-old-1");

    // 2. End-to-end HTTP + SSE verification
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, Some("history-secret"), TtsProviderKind::None);
    let state = AppState::from_config(config)
        .unwrap()
        .with_agent_bus_enabled(false);
    let state_for_assertions = state.clone();
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    // Register a standalone session with project + title metadata
    let reg_resp = client
        .post(format!("{base}/sessions/register"))
        .header(header::AUTHORIZATION, "Bearer history-secret")
        .json(&RegisterSessionRequest {
            peer: "agy-demo-7777".to_string(),
            harness: HarnessKind::Agy,
            host: "worker-1".to_string(),
            project: "demo-app".to_string(),
            title: Some("Release Prep".to_string()),
            nickname: None,
            listening: false,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(reg_resp.status(), 200);

    // Open SSE stream and confirm QueueSnapshot starts with empty dispatches
    let mut sse_resp = client
        .get(format!("{base}/stream"))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), 200);
    match next_sse_data_event(&mut sse_resp).await {
        StreamEvent::QueueSnapshot { dispatches, .. } => {
            assert!(dispatches.is_empty());
        }
        other => panic!("expected QueueSnapshot, got: {other:?}"),
    }

    // Send a Voxloop dispatch -> persists metadata, appears in GET /dispatches, emits dispatch_sent
    let send_resp = client
        .post(format!("{base}/dispatch/send"))
        .header("sec-fetch-site", "same-origin")
        .json(&DispatchSendRequest {
            peer: "agy-demo-7777".to_string(),
            source: SessionSource::Voxloop,
            text: "Run smoke checks on staging".to_string(),
            device_id: Some("phone-android".to_string()),
            attachment_ids: Vec::new(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(send_resp.status(), 200);
    let sent: DispatchSendResponse = send_resp.json().await.unwrap();
    assert!(sent.id.starts_with("disp-"));

    // SSE must emit dispatch_sent with metadata and delivered=false
    match next_sse_data_event(&mut sse_resp).await {
        StreamEvent::DispatchSent { dispatch } => {
            assert_eq!(dispatch.id, sent.id);
            assert_eq!(dispatch.peer, "agy-demo-7777");
            assert_eq!(dispatch.source, SessionSource::Voxloop);
            assert_eq!(dispatch.project.as_deref(), Some("demo-app"));
            assert_eq!(dispatch.title.as_deref(), Some("Release Prep"));
            assert_eq!(dispatch.text, "Run smoke checks on staging");
            assert_eq!(dispatch.from_device.as_deref(), Some("phone-android"));
            assert!(!dispatch.delivered);
            assert!(dispatch.delivered_at.is_none());
        }
        other => panic!("expected DispatchSent, got: {other:?}"),
    }

    // GET /dispatches reflects the pending dispatch
    let before_wait: Vec<SentDispatchItem> = client
        .get(format!("{base}/dispatches"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(before_wait.len(), 1);
    assert_eq!(before_wait[0].id, sent.id);
    assert_eq!(before_wait[0].project.as_deref(), Some("demo-app"));
    assert_eq!(before_wait[0].title.as_deref(), Some("Release Prep"));
    assert!(!before_wait[0].delivered);
    assert!(before_wait[0].delivered_at.is_none());

    // Draining via GET /sessions/{peer}/wait delivers it and emits dispatch_delivered
    let wait_res: DispatchWaitResponse = client
        .get(format!("{base}/sessions/agy-demo-7777/wait?timeout=5"))
        .header(header::AUTHORIZATION, "Bearer history-secret")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!wait_res.timed_out);
    assert_eq!(wait_res.dispatches.len(), 1);
    assert_eq!(wait_res.dispatches[0].id, sent.id);

    match next_sse_data_event(&mut sse_resp).await {
        StreamEvent::DispatchDelivered { ids, peer } => {
            assert_eq!(ids, vec![sent.id.clone()]);
            assert_eq!(peer, "agy-demo-7777");
        }
        other => panic!("expected DispatchDelivered, got: {other:?}"),
    }

    // GET /dispatches now shows delivered=true with delivered_at populated
    let after_wait: Vec<SentDispatchItem> = client
        .get(format!("{base}/dispatches"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after_wait.len(), 1);
    assert_eq!(after_wait[0].id, sent.id);
    assert!(after_wait[0].delivered);
    assert!(after_wait[0].delivered_at.is_some());

    // A fresh SSE connection includes the delivered dispatch in QueueSnapshot
    let mut sse_fresh = client
        .get(format!("{base}/stream"))
        .send()
        .await
        .unwrap();
    match next_sse_data_event(&mut sse_fresh).await {
        StreamEvent::QueueSnapshot { dispatches, .. } => {
            assert_eq!(dispatches.len(), 1);
            assert_eq!(dispatches[0].id, sent.id);
            assert!(dispatches[0].delivered);
        }
        other => panic!("expected QueueSnapshot on fresh SSE, got: {other:?}"),
    }

    // Persist an AgentBus dispatch and confirm GET /dispatches shows it delivered while /wait ignores it
    let persisted_bus = state_for_assertions
        .store
        .insert_dispatch(
            Some("bus-77"),
            "agy-demo-7777",
            SessionSource::AgentBus,
            Some("demo-app"),
            Some("Release Prep"),
            "Ping from bus",
            None,
            true,
            &[],
        )
        .unwrap();
    assert!(persisted_bus.delivered);

    let no_drain: DispatchWaitResponse = client
        .get(format!("{base}/sessions/agy-demo-7777/wait?timeout=50ms"))
        .header(header::AUTHORIZATION, "Bearer history-secret")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(no_drain.timed_out);
    assert!(no_drain.dispatches.is_empty());

    let all_dispatches: Vec<SentDispatchItem> = client
        .get(format!("{base}/dispatches"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(all_dispatches.len(), 2);
    assert!(all_dispatches.iter().any(|d| d.id == "bus-77" && d.source == SessionSource::AgentBus && d.delivered));
}

// ---------------------------------------------------------------------------
// 11. Default Catch-All Dispatch Config Persistence & Fallback Routing
// ---------------------------------------------------------------------------

#[tokio::test]
async fn dispatch_default_target_config_persists_routes_unaddressed_and_clears() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, Some("dispatch-cfg-secret"), TtsProviderKind::None);
    let state = AppState::from_config(config)
        .unwrap()
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    // Register two standalone sessions
    for (peer, project, title) in [
        ("agy-infra-cluster-55e5", "infra-cluster", "Main Antigravity"),
        ("agy-voxloop-c658", "voxloop", "VoxLoop Architecture"),
    ] {
        let resp = client
            .post(format!("{base}/sessions/register"))
            .header(header::AUTHORIZATION, "Bearer dispatch-cfg-secret")
            .json(&RegisterSessionRequest {
                peer: peer.to_string(),
                harness: HarnessKind::Agy,
                host: "workstation".to_string(),
                project: project.to_string(),
                title: Some(title.to_string()),
                nickname: None,
                listening: true,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
    }

    // Initially unset in both GET /dispatch/config and GET /config
    let initial_dispatch_cfg: DispatchConfigResponse = client
        .get(format!("{base}/dispatch/config"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(initial_dispatch_cfg.default_target, None);

    let initial_cfg: ServerConfigInfo = client
        .get(format!("{base}/config"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(initial_cfg.default_dispatch_target, None);

    // Cross-site PUT /dispatch/config must be blocked
    let blocked = client
        .put(format!("{base}/dispatch/config"))
        .header("sec-fetch-site", "cross-site")
        .json(&UpdateDispatchConfigRequest {
            default_target: Some("Main Antigravity".to_string()),
            friendly_names_enabled: None,
            session_nickname: None,
            session_order: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(blocked.status(), 403);

    // Set default target via PUT /dispatch/config
    let updated: DispatchConfigResponse = client
        .put(format!("{base}/dispatch/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateDispatchConfigRequest {
            default_target: Some("  Main Antigravity  ".to_string()),
            friendly_names_enabled: None,
            session_nickname: None,
            session_order: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated.default_target.as_deref(), Some("Main Antigravity"));

    // Persists across GET /dispatch/config and GET /config
    let fetched_dispatch_cfg: DispatchConfigResponse = client
        .get(format!("{base}/dispatch/config"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        fetched_dispatch_cfg.default_target.as_deref(),
        Some("Main Antigravity")
    );

    let fetched_cfg: ServerConfigInfo = client
        .get(format!("{base}/config"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        fetched_cfg.default_dispatch_target.as_deref(),
        Some("Main Antigravity")
    );

    // Unaddressed POST /dispatch/match with recent active_notify_peer (<=60s) beats default target
    let recent_notify_match: DispatchMatchResponse = client
        .post(format!("{base}/dispatch/match"))
        .header("sec-fetch-site", "same-origin")
        .json(&DispatchMatchRequest {
            transcript: "Thank you very much".to_string(),
            active_notify_peer: Some("agy-voxloop-c658".to_string()),
            active_notify_age_secs: Some(22),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let recent_matched = recent_notify_match
        .matched
        .expect("expected recent active_notify_peer match");
    assert_eq!(recent_matched.session.peer, "agy-voxloop-c658");
    assert!(!recent_notify_match.explicit_address);
    assert_eq!(
        recent_notify_match.routed_by.as_deref(),
        Some("active_notify")
    );
    assert_eq!(recent_notify_match.cleaned_body, "Thank you very much");

    // Expired active_notify_peer (>60s) falls back to configured default target
    let expired_notify_match: DispatchMatchResponse = client
        .post(format!("{base}/dispatch/match"))
        .header("sec-fetch-site", "same-origin")
        .json(&DispatchMatchRequest {
            transcript: "Thank you very much".to_string(),
            active_notify_peer: Some("agy-voxloop-c658".to_string()),
            active_notify_age_secs: Some(61),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let expired_matched = expired_notify_match
        .matched
        .expect("expected default fallback after 60s expiry");
    assert_eq!(expired_matched.session.peer, "agy-infra-cluster-55e5");
    assert!(!expired_notify_match.explicit_address);
    assert_eq!(expired_notify_match.routed_by.as_deref(), Some("default"));

    // Unaddressed POST /dispatch/match without active_notify falls back to Main Antigravity
    let unaddressed_match: DispatchMatchResponse = client
        .post(format!("{base}/dispatch/match"))
        .header("sec-fetch-site", "same-origin")
        .json(&DispatchMatchRequest {
            transcript: "Check why the staging build failed".to_string(),
            active_notify_peer: None,
            active_notify_age_secs: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let matched = unaddressed_match
        .matched
        .expect("expected default fallback match");
    assert_eq!(matched.session.peer, "agy-infra-cluster-55e5");
    assert_eq!(matched.reason, "default session (Main Antigravity)");
    assert_eq!(unaddressed_match.address_phrase, None);
    assert_eq!(
        unaddressed_match.cleaned_body,
        "Check why the staging build failed"
    );

    // Explicitly addressed POST /dispatch/match still routes to VoxLoop
    let addressed_match: DispatchMatchResponse = client
        .post(format!("{base}/dispatch/match"))
        .header("sec-fetch-site", "same-origin")
        .json(&DispatchMatchRequest {
            transcript: "VoxLoop, add a retry button".to_string(),
            active_notify_peer: None,
            active_notify_age_secs: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let explicit = addressed_match
        .matched
        .expect("expected explicit VoxLoop match");
    assert_eq!(explicit.session.peer, "agy-voxloop-c658");
    assert_eq!(addressed_match.address_phrase.as_deref(), Some("VoxLoop"));
    assert_eq!(addressed_match.cleaned_body, "add a retry button");

    // Clearing via empty string removes setting cleanly
    let cleared: DispatchConfigResponse = client
        .put(format!("{base}/dispatch/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateDispatchConfigRequest {
            default_target: Some("".to_string()),
            friendly_names_enabled: None,
            session_nickname: None,
            session_order: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cleared.default_target, None);

    let after_clear_cfg: ServerConfigInfo = client
        .get(format!("{base}/config"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after_clear_cfg.default_dispatch_target, None);

    // Unaddressed POST /dispatch/match returns matched: None once cleared
    let unmatched: DispatchMatchResponse = client
        .post(format!("{base}/dispatch/match"))
        .header("sec-fetch-site", "same-origin")
        .json(&DispatchMatchRequest {
            transcript: "Check why the staging build failed".to_string(),
            active_notify_peer: None,
            active_notify_age_secs: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(unmatched.matched.is_none());
}

// ---------------------------------------------------------------------------
// 12. Per-Voice Speed Configuration Persistence & Forwarding to TTS
// ---------------------------------------------------------------------------

#[tokio::test]
async fn per_voice_speed_config_persists_forwards_to_tts_and_resets() {

    let captured_bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let captured_clone = Arc::clone(&captured_bodies);
    let wav_response = Arc::new(make_silent_wav_16k(3200));
    let wav_clone = Arc::clone(&wav_response);

    let mock_tts = Router::new()
        .route(
            "/v1/audio/voices",
            get(|| async {
                Json(json!({
                    "voices": [
                        {
                            "id": "nova_warm",
                            "label": "Nova Warm",
                            "description": "Warm voice",
                            "accent": "American",
                            "gender": "Female"
                        },
                        {
                            "id": "atlas_deep",
                            "label": "Atlas Deep",
                            "description": "Deep announcer voice",
                            "accent": "British",
                            "gender": "Male"
                        }
                    ]
                }))
            }),
        )
        .route(
            "/v1/audio/speech",
            post(move |Json(body): Json<Value>| {
                let log = Arc::clone(&captured_clone);
                let bytes = Arc::clone(&wav_clone);
                async move {
                    log.lock().unwrap().push(body);
                    ([(header::CONTENT_TYPE, "audio/wav")], bytes.as_ref().clone())
                }
            }),
        );

    let tts_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tts_addr = tts_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(tts_listener, mock_tts).await.unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let mut config = test_config(&tmp, None, TtsProviderKind::OpenaiCompat);
    config.default_voice = Some("nova_warm".to_string());
    config.intro_voice = Some("atlas_deep".to_string());

    let store = Store::open(&config.db_path(), &config.audio_dir()).unwrap();
    let tts: Arc<dyn TtsProvider> = Arc::new(OpenAiCompatProvider::new(
        format!("http://{tts_addr}"),
        None,
        "mock-tts",
        Some("nova_warm".to_string()),
    ));
    let stt = Arc::new(SttService::new(&config));
    let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone()).unwrap();
    let state = AppState::with_components(config, store, Some(tts), stt, push)
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    // 1. Initially voice_speeds is empty
    let initial: VoicesCatalogResponse = client
        .get(format!("{base}/voices"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(initial.voice_speeds.is_empty());

    // Reject empty voice_id
    let bad_resp = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            default_voice: None,
            intro_voice: None,
            voice_speed: Some(VoiceSpeedUpdate {
                voice_id: "   ".to_string(),
                speed: 1.2,
            }),
            model_id: None,
            session_voice: None,
            session_speed: None,
            pause_preset: None,
            preferred_voice_provider: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(bad_resp.status(), 400);

    // 2. Set speed 1.2 for nova_warm and 1.15 for intro voice atlas_deep; verify persistence in GET /voices
    let updated: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            default_voice: None,
            intro_voice: None,
            voice_speed: Some(VoiceSpeedUpdate {
                voice_id: "nova_warm".to_string(),
                speed: 1.2,
            }),
            model_id: None,
            session_voice: None,
            session_speed: None,
            pause_preset: None,
            preferred_voice_provider: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated.voice_speeds.get("nova_warm").copied(), Some(1.2));

    let _: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            default_voice: None,
            intro_voice: None,
            voice_speed: Some(VoiceSpeedUpdate {
                voice_id: "atlas_deep".to_string(),
                speed: 1.15,
            }),
            model_id: None,
            session_voice: None,
            session_speed: None,
            pause_preset: None,
            preferred_voice_provider: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let fetched: VoicesCatalogResponse = client
        .get(format!("{base}/voices"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(fetched.voice_speeds.get("nova_warm").copied(), Some(1.2));
    assert_eq!(fetched.voice_speeds.get("atlas_deep").copied(), Some(1.15));

    // 3. POST /voices/preview sends speed: 1.2
    let preview_fast: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "nova_warm".to_string(),
            text: Some("Speed test preview.".to_string()),
            model_id: None,
            pause_preset: None,
            speed: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!preview_fast.cached);

    {
        let bodies = captured_bodies.lock().unwrap();
        assert_eq!(bodies.len(), 1);
        assert_eq!(bodies[0]["voice"], "nova_warm");
        let spd = bodies[0]["speed"].as_f64().expect("expected speed in preview request");
        assert!((spd - 1.2).abs() < 0.001, "expected 1.2, got {spd}");
    }

    // 4. POST /messages sends speed: 1.2 for body (nova_warm) and speed: 1.15 for intro (atlas_deep)
    let created_fast: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&sample_create_req(MessageMode::Notify, "Speed test message."))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(created_fast.message.intro_audio_url.is_some());
    assert!(created_fast.message.audio_url.is_none());
    let fast_ready = wait_for_message_audio(&client, &base, &created_fast.message.id).await;
    assert!(fast_ready.audio_url.is_some());

    {
        let bodies = captured_bodies.lock().unwrap();
        assert_eq!(bodies.len(), 3, "expected preview + intro + body calls: {bodies:?}");
        let body_call = bodies
            .iter()
            .find(|b| b["input"] == "Speed test message.")
            .expect("missing body TTS call");
        assert_eq!(body_call["voice"], "nova_warm");
        let body_spd = body_call["speed"].as_f64().expect("expected speed on body call");
        assert!((body_spd - 1.2).abs() < 0.001, "expected 1.2, got {body_spd}");

        let intro_call = bodies
            .iter()
            .find(|b| b["voice"] == "atlas_deep")
            .expect("missing intro TTS call");
        let intro_spd = intro_call["speed"].as_f64().expect("expected speed on intro call");
        assert!((intro_spd - 1.15).abs() < 0.001, "expected 1.15, got {intro_spd}");
    }

    // 5. Reset both voices back to 1.0 -> removed from voice_speeds and omitted from TTS JSON
    for voice_id in ["nova_warm", "atlas_deep"] {
        let _: VoicesCatalogResponse = client
            .put(format!("{base}/voices/config"))
            .header("sec-fetch-site", "same-origin")
            .json(&UpdateVoiceConfigRequest {
                default_voice: None,
                intro_voice: None,
                voice_speed: Some(VoiceSpeedUpdate {
                    voice_id: voice_id.to_string(),
                    speed: 1.0,
                }),
                model_id: None,
                session_voice: None,
                session_speed: None,
                pause_preset: None,
                preferred_voice_provider: None,
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
    }

    let reset_catalog: VoicesCatalogResponse = client
        .get(format!("{base}/voices"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(reset_catalog.voice_speeds.is_empty());

    // Preview with same text at 1.0 must miss the 1.2 cache and omit "speed"
    let preview_default: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "nova_warm".to_string(),
            text: Some("Speed test preview.".to_string()),
            model_id: None,
            pause_preset: None,
            speed: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!preview_default.cached);
    assert_ne!(preview_default.audio_url, preview_fast.audio_url);

    // Message with same text at 1.0 must miss the 1.2 cache and omit "speed"
    let created_default: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&sample_create_req(MessageMode::Notify, "Speed test message."))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_ne!(
        created_default.message.intro_audio_url,
        created_fast.message.intro_audio_url
    );
    let default_ready = wait_for_message_audio(&client, &base, &created_default.message.id).await;
    assert_ne!(default_ready.audio_url, fast_ready.audio_url);

    {
        let bodies = captured_bodies.lock().unwrap();
        assert_eq!(bodies.len(), 6, "expected 3 more calls after reset: {bodies:?}");
        for body in &bodies[3..] {
            assert!(
                body.get("speed").is_none(),
                "expected speed omitted at 1.0, got: {body:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 13. Parallel Intro Playback: Immediate Intro, Async Body via SSE, Cache Hit
// ---------------------------------------------------------------------------

#[tokio::test]
async fn parallel_intro_playback_sse_audio_ready_cache_hit_and_migration() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    // 1. Verify idempotent ALTER TABLE migration for pre-existing messages table lacking intro columns
    let mig_tmp = TempDir::new().unwrap();
    let mig_db = mig_tmp.path().join("legacy_msgs.db");
    {
        let conn = rusqlite::Connection::open(&mig_db).unwrap();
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
                spoken_text TEXT NOT NULL,
                lang TEXT NOT NULL,
                voice_id TEXT NOT NULL,
                choices_json TEXT NOT NULL,
                audio_hash TEXT,
                audio_url TEXT,
                duration_ms INTEGER,
                reply_text TEXT,
                reply_via TEXT,
                created_at TEXT NOT NULL,
                replied_at TEXT
            );
            INSERT INTO messages (
                id, mode, status, agent_peer, harness, host, project,
                session_title, spoken_text, lang, voice_id, choices_json,
                audio_hash, audio_url, duration_ms, reply_text, reply_via,
                created_at, replied_at
            ) VALUES (
                'msg-legacy-1', 'notify', 'waiting', 'agy-old', 'agy', 'host', 'demo',
                NULL, 'Old message', 'en', 'af_heart', '[]',
                NULL, NULL, NULL, NULL, NULL,
                '2026-01-01T00:00:00Z', NULL
            );",
        )
        .unwrap();
    }
    let mig_store = Store::open(&mig_db, &mig_tmp.path().join("audio")).unwrap();
    let legacy_msg = mig_store.get_message("msg-legacy-1").unwrap().unwrap();
    assert_eq!(legacy_msg.intro_audio_url, None);
    assert_eq!(legacy_msg.intro_duration_ms, None);

    // 2. Mock TTS server with a small delay on body synthesis to verify non-blocking POST /messages
    let tts_calls = Arc::new(AtomicUsize::new(0));
    let tts_calls_clone = Arc::clone(&tts_calls);
    let wav_response = Arc::new(make_silent_wav_16k(3200));
    let wav_clone = Arc::clone(&wav_response);

    let mock_tts = Router::new().route(
        "/v1/audio/speech",
        post(move |Json(body): Json<Value>| {
            let counter = Arc::clone(&tts_calls_clone);
            let bytes = Arc::clone(&wav_clone);
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                let input = body["input"].as_str().unwrap_or("");
                if !input.starts_with("New message from ") {
                    tokio::time::sleep(Duration::from_millis(80)).await;
                }
                ([(header::CONTENT_TYPE, "audio/wav")], bytes.as_ref().clone())
            }
        }),
    );

    let tts_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tts_addr = tts_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(tts_listener, mock_tts).await.unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let mut config = test_config(&tmp, None, TtsProviderKind::OpenaiCompat);
    config.default_voice = Some("nova_warm".to_string());
    config.intro_voice = Some("atlas_deep".to_string());
    config.lead_in_ms = 300;

    let store = Store::open(&config.db_path(), &config.audio_dir()).unwrap();
    let tts: Arc<dyn TtsProvider> = Arc::new(OpenAiCompatProvider::new(
        format!("http://{tts_addr}"),
        None,
        "mock-tts",
        Some("nova_warm".to_string()),
    ));
    let stt = Arc::new(SttService::new(&config));
    let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone()).unwrap();
    let state = AppState::with_components(config, store, Some(tts), stt, push)
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    // Open SSE stream before sending message
    let mut sse_resp = client.get(format!("{base}/stream")).send().await.unwrap();
    assert_eq!(sse_resp.status(), 200);
    match next_sse_data_event(&mut sse_resp).await {
        StreamEvent::QueueSnapshot { messages, .. } => assert!(messages.is_empty()),
        other => panic!("expected QueueSnapshot, got: {other:?}"),
    }

    // First POST /messages with uncached body returns immediately with intro_audio_url and audio_url=None
    let created1: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&sample_create_req(
            MessageMode::Notify,
            "Parallel intro playback is live.",
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(created1.message.intro_audio_url.is_some());
    assert!(created1.message.intro_duration_ms.is_some());
    assert!(created1.message.audio_url.is_none());
    assert!(created1.message.duration_ms.is_none());

    // SSE delivers message_created first, then message_audio_ready with a fetchable audio_url
    match next_sse_data_event(&mut sse_resp).await {
        StreamEvent::MessageCreated { message, .. } => {
            assert_eq!(message.id, created1.message.id);
            assert_eq!(message.intro_audio_url, created1.message.intro_audio_url);
            assert!(message.audio_url.is_none());
        }
        other => panic!("expected MessageCreated, got: {other:?}"),
    }

    let delivered_audio_url = match next_sse_data_event(&mut sse_resp).await {
        StreamEvent::MessageAudioReady {
            id,
            audio_url,
            duration_ms,
            error,
        } => {
            assert_eq!(id, created1.message.id);
            assert!(error.is_none());
            assert!(duration_ms.is_some());
            audio_url.expect("expected audio_url in MessageAudioReady")
        }
        other => panic!("expected MessageAudioReady, got: {other:?}"),
    };

    let audio_resp = client
        .get(format!("http://{addr}{delivered_audio_url}"))
        .send()
        .await
        .unwrap();
    assert_eq!(audio_resp.status(), 200);
    assert!(!audio_resp.bytes().await.unwrap().is_empty());

    // GET /messages/{id} reflects the persisted body audio_url as well as intro_audio_url
    let fetched1: VoiceMessage = client
        .get(format!("{base}/messages/{}", created1.message.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(fetched1.intro_audio_url, created1.message.intro_audio_url);
    assert_eq!(fetched1.audio_url.as_deref(), Some(delivered_audio_url.as_str()));
    assert_eq!(tts_calls.load(Ordering::SeqCst), 2);

    // Second identical POST /messages hits cache for both intro and body immediately
    let created2: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&sample_create_req(
            MessageMode::Notify,
            "Parallel intro playback is live.",
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(created2.message.intro_audio_url, created1.message.intro_audio_url);
    assert_eq!(
        created2.message.audio_url.as_deref(),
        Some(delivered_audio_url.as_str())
    );
    assert!(created2.message.duration_ms.is_some());
    assert_eq!(tts_calls.load(Ordering::SeqCst), 2);
}

// ---------------------------------------------------------------------------
// 14. Live TTS Model Switching & Model-Aware Audio Cache Namespacing
// ---------------------------------------------------------------------------

#[tokio::test]
async fn live_tts_model_switching_and_model_aware_audio_cache() {

    #[derive(Clone)]
    struct MockSidecarState {
        active_model: Arc<Mutex<String>>,
        switch_requests: Arc<Mutex<Vec<String>>>,
        speech_requests: Arc<Mutex<Vec<Value>>>,
    }

    let sidecar_state = MockSidecarState {
        active_model: Arc::new(Mutex::new("model-a".to_string())),
        switch_requests: Arc::new(Mutex::new(Vec::new())),
        speech_requests: Arc::new(Mutex::new(Vec::new())),
    };

    let models_json = || {
        json!([
            {
                "id": "model-a",
                "label": "Qwen3-TTS 0.6B-Base (Fast)",
                "description": "Fast low-latency synthesis"
            },
            {
                "id": "model-b",
                "label": "Qwen3-TTS 1.7B-Base (Rich)",
                "description": "Higher fidelity expressive synthesis"
            }
        ])
    };

    let mock_tts = Router::new()
        .route(
            "/v1/audio/voices",
            get(move |State(st): State<MockSidecarState>| async move {
                let active = st.active_model.lock().unwrap().clone();
                Json(json!({
                    "voices": [
                        {
                            "id": "nova_warm",
                            "label": "Nova Warm",
                            "description": "Warm voice",
                            "accent": "American",
                            "gender": "Female",
                            "tempo": 1.0
                        }
                    ],
                    "default_voice": "nova_warm",
                    "active_model": active,
                    "models": models_json()
                }))
            }),
        )
        .route(
            "/v1/audio/model",
            post(
                move |State(st): State<MockSidecarState>, Json(body): Json<Value>| async move {
                    let requested = body["model_id"].as_str().unwrap_or("").trim().to_string();
                    st.switch_requests.lock().unwrap().push(requested.clone());
                    if requested != "model-a" && requested != "model-b" {
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({ "error": format!("unknown model: {requested}") })),
                        );
                    }
                    *st.active_model.lock().unwrap() = requested.clone();
                    (
                        StatusCode::OK,
                        Json(json!({
                            "ok": true,
                            "active_model": requested,
                            "models": models_json()
                        })),
                    )
                },
            ),
        )
        .route(
            "/v1/audio/speech",
            post(
                move |State(st): State<MockSidecarState>, Json(body): Json<Value>| async move {
                    st.speech_requests.lock().unwrap().push(body);
                    let active = st.active_model.lock().unwrap().clone();
                    let bytes = if active == "model-b" {
                        b"OggS-AUDIO-MODEL-B".to_vec()
                    } else {
                        b"OggS-AUDIO-MODEL-A".to_vec()
                    };
                    ([(header::CONTENT_TYPE, "audio/ogg;codecs=opus")], bytes)
                },
            ),
        )
        .with_state(sidecar_state.clone());

    let tts_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tts_addr = tts_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(tts_listener, mock_tts).await.unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let mut config = test_config(&tmp, None, TtsProviderKind::OpenaiCompat);
    config.default_voice = Some("nova_warm".to_string());

    let store = Store::open(&config.db_path(), &config.audio_dir()).unwrap();
    // Initialize with a stale env model name to confirm fetch_catalog syncs active_model from sidecar
    let tts: Arc<dyn TtsProvider> = Arc::new(OpenAiCompatProvider::new(
        format!("http://{tts_addr}"),
        None,
        "stale-startup-model",
        Some("nova_warm".to_string()),
    ));
    let stt = Arc::new(SttService::new(&config));
    let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone()).unwrap();
    let state = AppState::with_components(config, store, Some(tts), stt, push)
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    // 1. GET /voices exposes active_model and models from sidecar
    let catalog: VoicesCatalogResponse = client
        .get(format!("{base}/voices"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(catalog.active_model.as_deref(), Some("model-a"));
    assert_eq!(catalog.models.len(), 2);
    assert_eq!(catalog.models[0].id, "model-a");
    assert_eq!(catalog.models[0].label, "Qwen3-TTS 0.6B-Base (Fast)");
    assert_eq!(catalog.models[1].id, "model-b");
    assert_eq!(catalog.models[1].label, "Qwen3-TTS 1.7B-Base (Rich)");

    // 2. Preview caches under model-a
    let preview_req = VoicePreviewRequest {
        voice_id: "nova_warm".to_string(),
        text: Some("Model cache isolation check.".to_string()),
        model_id: None,
        pause_preset: None,
        speed: None,
    };
    let preview_a1: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&preview_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!preview_a1.cached);

    let preview_a2: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&preview_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(preview_a2.cached);
    assert_eq!(preview_a2.audio_url, preview_a1.audio_url);

    let audio_a = client
        .get(format!("http://{addr}{}", preview_a1.audio_url))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(audio_a.as_ref(), b"OggS-AUDIO-MODEL-A");
    {
        let speech = sidecar_state.speech_requests.lock().unwrap();
        assert_eq!(speech.len(), 1);
        assert_eq!(speech[0]["model"], "model-a");
    }

    // 3. Reject empty and unknown model_id with 400
    let empty_resp = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            default_voice: None,
            intro_voice: None,
            voice_speed: None,
            model_id: Some("   ".to_string()),
            session_voice: None,
            session_speed: None,
            pause_preset: None,
            preferred_voice_provider: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(empty_resp.status(), 400);

    let unknown_resp = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            default_voice: None,
            intro_voice: None,
            voice_speed: None,
            model_id: Some("model-unknown".to_string()),
            session_voice: None,
            session_speed: None,
            pause_preset: None,
            preferred_voice_provider: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(unknown_resp.status(), 400);

    // 4. Switch to model-b via PUT /voices/config
    let switched_b: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            default_voice: None,
            intro_voice: None,
            voice_speed: None,
            model_id: Some("model-b".to_string()),
            session_voice: None,
            session_speed: None,
            pause_preset: None,
            preferred_voice_provider: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(switched_b.active_model.as_deref(), Some("model-b"));
    assert_eq!(
        sidecar_state.switch_requests.lock().unwrap().as_slice(),
        &["model-unknown".to_string(), "model-b".to_string()]
    );

    // 5. Same preview voice + text now synthesizes under model-b with a DIFFERENT audio_url
    let preview_b: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&preview_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!preview_b.cached);
    assert_ne!(preview_b.audio_url, preview_a1.audio_url);

    let audio_b = client
        .get(format!("http://{addr}{}", preview_b.audio_url))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(audio_b.as_ref(), b"OggS-AUDIO-MODEL-B");
    {
        let speech = sidecar_state.speech_requests.lock().unwrap();
        assert_eq!(speech.len(), 2);
        assert_eq!(speech[1]["model"], "model-b");
    }

    // 5b. While model-b is active, targeting model-a hits model-a's cached preview with 200 OK
    // without switching the active model away from model-b
    let preview_a_from_b_resp = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "nova_warm".to_string(),
            text: Some("Model cache isolation check.".to_string()),
            model_id: Some("model-a".to_string()),
            pause_preset: None,
            speed: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(preview_a_from_b_resp.status(), 200);
    let preview_a_from_b: VoicePreviewResponse = preview_a_from_b_resp.json().await.unwrap();
    assert!(preview_a_from_b.cached);
    assert_eq!(preview_a_from_b.audio_url, preview_a1.audio_url);
    assert_eq!(sidecar_state.speech_requests.lock().unwrap().len(), 2);
    assert_eq!(sidecar_state.active_model.lock().unwrap().as_str(), "model-b");
    assert_eq!(
        sidecar_state.switch_requests.lock().unwrap().as_slice(),
        &["model-unknown".to_string(), "model-b".to_string()]
    );

    let audio_a_from_b = client
        .get(format!("http://{addr}{}", preview_a_from_b.audio_url))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(audio_a_from_b.as_ref(), b"OggS-AUDIO-MODEL-A");

    // 5c. While model-b is active, requesting an uncached phrase for model-a returns 409 Conflict
    // without synthesizing or switching models
    let uncached_a_resp = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "nova_warm".to_string(),
            text: Some("Uncached custom phrase for model-a.".to_string()),
            model_id: Some("model-a".to_string()),
            pause_preset: None,
            speed: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(uncached_a_resp.status(), 409);
    let uncached_a_err: Value = uncached_a_resp.json().await.unwrap();
    assert_eq!(
        uncached_a_err["error"].as_str(),
        Some("Preview for model 'model-a' is not cached yet. Switch to that model to generate uncached phrases.")
    );
    assert_eq!(sidecar_state.speech_requests.lock().unwrap().len(), 2);
    assert_eq!(sidecar_state.active_model.lock().unwrap().as_str(), "model-b");
    assert_eq!(
        sidecar_state.switch_requests.lock().unwrap().as_slice(),
        &["model-unknown".to_string(), "model-b".to_string()]
    );

    // 5d. Targeting the active model (model-b) with an uncached phrase synthesizes live and caches
    let explicit_b_req = VoicePreviewRequest {
        voice_id: "nova_warm".to_string(),
        text: Some("Uncached custom phrase for active model-b.".to_string()),
        model_id: Some("model-b".to_string()),
        pause_preset: None,
        speed: None,
    };
    let explicit_b_first: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&explicit_b_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!explicit_b_first.cached);
    {
        let speech = sidecar_state.speech_requests.lock().unwrap();
        assert_eq!(speech.len(), 3);
        assert_eq!(speech[2]["model"], "model-b");
    }

    let explicit_b_second: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&explicit_b_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(explicit_b_second.cached);
    assert_eq!(explicit_b_second.audio_url, explicit_b_first.audio_url);
    assert_eq!(sidecar_state.speech_requests.lock().unwrap().len(), 3);

    // 6. Switching back to model-a hits model-a's cached preview cleanly without re-synthesizing
    let switched_a: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            default_voice: None,
            intro_voice: None,
            voice_speed: None,
            model_id: Some("model-a".to_string()),
            session_voice: None,
            session_speed: None,
            pause_preset: None,
            preferred_voice_provider: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(switched_a.active_model.as_deref(), Some("model-a"));

    let preview_a3: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&preview_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(preview_a3.cached);
    assert_eq!(preview_a3.audio_url, preview_a1.audio_url);
    assert_eq!(sidecar_state.speech_requests.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn message_links_round_trip_and_validate_schemes() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, None, TtsProviderKind::None);
    let state = AppState::from_config(config).unwrap();
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let base = format!("http://{addr}{API_PREFIX}");
    let client = reqwest::Client::new();

    // Connect SSE stream before posting so we observe message_created carrying links
    let mut sse_resp = client.get(format!("{base}/stream")).send().await.unwrap();
    assert_eq!(sse_resp.status(), 200);
    match next_sse_data_event(&mut sse_resp).await {
        StreamEvent::QueueSnapshot { .. } => {}
        other => panic!("expected QueueSnapshot, got: {other:?}"),
    }

    // 1. Valid links: explicit trimmed label + empty label auto-derived from host + long label clamped <= 80
    let long_label = "A".repeat(120);
    let mut req = sample_create_req(MessageMode::Ask, "Please review the plan.");
    req.links = vec![
        MessageLink {
            label: "  Review Plan  ".to_string(),
            url: "  https://artifacts.example.com/plan?v=2&mode=full  ".to_string(),
        },
        MessageLink {
            label: "   ".to_string(),
            url: "HTTPS://example.com/docs/guide?ref=top".to_string(),
        },
        MessageLink {
            label: long_label,
            url: "http://localhost:8080/status".to_string(),
        },
    ];

    let create_resp = client
        .post(format!("{base}/messages"))
        .json(&req)
        .send()
        .await
        .unwrap();
    assert_eq!(create_resp.status(), 201);
    let created: CreateMessageResponse = create_resp.json().await.unwrap();
    let expected_links = vec![
        MessageLink {
            label: "Review Plan".to_string(),
            url: "https://artifacts.example.com/plan?v=2&mode=full".to_string(),
        },
        MessageLink {
            label: "Open example.com".to_string(),
            url: "HTTPS://example.com/docs/guide?ref=top".to_string(),
        },
        MessageLink {
            label: "A".repeat(80),
            url: "http://localhost:8080/status".to_string(),
        },
    ];
    assert_eq!(created.message.links, expected_links);

    // 2. SSE message_created includes sanitized links
    match next_sse_data_event(&mut sse_resp).await {
        StreamEvent::MessageCreated { message, .. } => {
            assert_eq!(message.id, created.message.id);
            assert_eq!(message.links, expected_links);
        }
        other => panic!("expected MessageCreated, got: {other:?}"),
    }

    // 3. Persisted through SQLite and returned by GET /messages & GET /messages/{id}
    let listed: Vec<VoiceMessage> = client
        .get(format!("{base}/messages"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].links, expected_links);

    let fetched: VoiceMessage = client
        .get(format!("{base}/messages/{}", created.message.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(fetched.links, expected_links);

    // 4. Reject unsafe schemes, whitespace/control chars, missing host, and > 8 links with 400
    for bad_url in [
        "javascript:alert(1)",
        "JAVASCRIPT:alert(1)",
        "file:///etc/passwd",
        "data:text/html,<script>alert(1)</script>",
        "https://example.com/bad url",
        "https://example.com/ctrl\nchar",
        "https://",
        "not-a-url",
    ] {
        let mut bad_req = sample_create_req(MessageMode::Notify, "Invalid link test.");
        bad_req.links = vec![MessageLink {
            label: "Bad".to_string(),
            url: bad_url.to_string(),
        }];
        let resp = client
            .post(format!("{base}/messages"))
            .json(&bad_req)
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "expected 400 Bad Request for url '{bad_url}'"
        );
    }

    let mut too_many = sample_create_req(MessageMode::Notify, "Too many links.");
    too_many.links = (0..9)
        .map(|i| MessageLink {
            label: format!("Link {i}"),
            url: format!("https://example.com/{i}"),
        })
        .collect();
    let too_many_resp = client
        .post(format!("{base}/messages"))
        .json(&too_many)
        .send()
        .await
        .unwrap();
    assert_eq!(too_many_resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn per_message_speed_override_forwards_to_tts_and_isolates_audio_cache() {

    let captured_bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let captured_clone = Arc::clone(&captured_bodies);
    let wav_response = Arc::new(make_silent_wav_16k(3200));
    let wav_clone = Arc::clone(&wav_response);

    let mock_tts = Router::new().route(
        "/v1/audio/speech",
        post(move |Json(body): Json<Value>| {
            let log = Arc::clone(&captured_clone);
            let bytes = Arc::clone(&wav_clone);
            async move {
                log.lock().unwrap().push(body);
                ([(header::CONTENT_TYPE, "audio/wav")], bytes.as_ref().clone())
            }
        }),
    );

    let tts_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tts_addr = tts_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(tts_listener, mock_tts).await.unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let mut config = test_config(&tmp, None, TtsProviderKind::OpenaiCompat);
    config.default_voice = Some("nova_warm".to_string());

    let store = Store::open(&config.db_path(), &config.audio_dir()).unwrap();
    let tts: Arc<dyn TtsProvider> = Arc::new(OpenAiCompatProvider::new(
        format!("http://{tts_addr}"),
        None,
        "mock-tts",
        Some("nova_warm".to_string()),
    ));
    let stt = Arc::new(SttService::new(&config));
    let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone()).unwrap();
    let state = AppState::with_components(config, store, Some(tts), stt, push)
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");
    let phrase = "Per-message speed override check.";

    // Configure per-voice speed 0.90 for nova_warm so we verify per-message speed overrides it
    let cfg_resp = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            default_voice: None,
            intro_voice: None,
            voice_speed: Some(VoiceSpeedUpdate {
                voice_id: "nova_warm".to_string(),
                speed: 0.9,
            }),
            model_id: None,
            session_voice: None,
            session_speed: None,
            pause_preset: None,
            preferred_voice_provider: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(cfg_resp.status(), StatusCode::OK);

    // 1. speed=None uses configured per-voice speed (0.90)
    let created_cfg: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&sample_create_req(MessageMode::Notify, phrase))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ready_cfg = wait_for_message_audio(&client, &base, &created_cfg.message.id).await;
    let url_090 = ready_cfg.audio_url.expect("expected audio_url at 0.90");
    {
        let bodies = captured_bodies.lock().unwrap();
        assert_eq!(bodies.len(), 1);
        let spd = bodies[0]["speed"].as_f64().expect("expected speed 0.9");
        assert!((spd - 0.9).abs() < 0.001, "expected 0.9, got {spd}");
    }

    // 2. speed=Some(1.25) overrides per-voice 0.90 and gets a distinct audio_url
    let mut req_125 = sample_create_req(MessageMode::Notify, phrase);
    req_125.speed = Some(1.25);
    let created_125: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&req_125)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ready_125 = wait_for_message_audio(&client, &base, &created_125.message.id).await;
    let url_125 = ready_125.audio_url.expect("expected audio_url at 1.25");
    assert_ne!(url_125, url_090);
    {
        let bodies = captured_bodies.lock().unwrap();
        assert_eq!(bodies.len(), 2);
        let spd = bodies[1]["speed"].as_f64().expect("expected speed 1.25");
        assert!((spd - 1.25).abs() < 0.001, "expected 1.25, got {spd}");
    }

    // 3. Repeat speed=Some(1.25) hits cache immediately with no extra TTS call
    let created_125_cached: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&req_125)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        created_125_cached.message.audio_url.as_deref(),
        Some(url_125.as_str())
    );
    assert_eq!(captured_bodies.lock().unwrap().len(), 2);

    // 4. speed=Some(1.0) overrides per-voice 0.90 back to default 1.0 (omits speed, distinct cache URL)
    let mut req_100 = sample_create_req(MessageMode::Notify, phrase);
    req_100.speed = Some(1.0);
    let created_100: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&req_100)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ready_100 = wait_for_message_audio(&client, &base, &created_100.message.id).await;
    let url_100 = ready_100.audio_url.expect("expected audio_url at 1.0");
    assert_ne!(url_100, url_090);
    assert_ne!(url_100, url_125);
    {
        let bodies = captured_bodies.lock().unwrap();
        assert_eq!(bodies.len(), 3);
        assert!(
            bodies[2].get("speed").is_none(),
            "expected speed omitted at 1.0, got: {:?}",
            bodies[2]
        );
    }

    // 5. Out-of-range speed is normalized/clamped cleanly (2.5 -> 1.5)
    let mut req_clamped = sample_create_req(MessageMode::Notify, phrase);
    req_clamped.speed = Some(2.5);
    let created_clamped: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&req_clamped)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ready_clamped = wait_for_message_audio(&client, &base, &created_clamped.message.id).await;
    let url_150 = ready_clamped.audio_url.expect("expected audio_url at 1.5");
    assert_ne!(url_150, url_125);
    assert_ne!(url_150, url_100);
    {
        let bodies = captured_bodies.lock().unwrap();
        assert_eq!(bodies.len(), 4);
        let spd = bodies[3]["speed"].as_f64().expect("expected speed 1.5");
        assert!((spd - 1.5).abs() < 0.001, "expected 1.5, got {spd}");
    }

    // 6. Non-finite speed (1e39 overflows f32 to inf) returns 400 Bad Request
    let inf_payload = json!({
        "mode": "notify",
        "agent_peer": "agent-alpha",
        "harness": "claude",
        "host": "dev-box",
        "project": "demo-repo",
        "spoken_text": "Overflow speed check.",
        "speed": 1e39_f64
    });
    let inf_resp = client
        .post(format!("{base}/messages"))
        .json(&inf_payload)
        .send()
        .await
        .unwrap();
    assert_eq!(inf_resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(captured_bodies.lock().unwrap().len(), 4);
}


// ---------------------------------------------------------------------------
// 15. Stage-2 Optional LLM Dispatch Router: Semantic Routing, Allow-List, Timeout Fallback
// ---------------------------------------------------------------------------

#[tokio::test]
async fn stage2_llm_dispatch_routes_semantic_validates_allowlist_and_falls_back_on_error() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Clone)]
    struct MockLlmState {
        mode: Arc<Mutex<String>>,
        calls: Arc<AtomicUsize>,
        captured_prompts: Arc<Mutex<Vec<Value>>>,
    }

    let llm_state = MockLlmState {
        mode: Arc::new(Mutex::new("semantic".to_string())),
        calls: Arc::new(AtomicUsize::new(0)),
        captured_prompts: Arc::new(Mutex::new(Vec::new())),
    };

    let mock_llm = Router::new()
        .route(
            "/v1/chat/completions",
            post(
                |State(st): State<MockLlmState>,
                 headers: HeaderMap,
                 Json(body): Json<Value>| async move {
                    assert_eq!(
                        headers
                            .get(header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok()),
                        Some("Bearer llm-test-key")
                    );
                    st.calls.fetch_add(1, Ordering::SeqCst);
                    st.captured_prompts.lock().unwrap().push(body);

                    let mode = st.mode.lock().unwrap().clone();
                    match mode.as_str() {
                        "semantic" => (
                            StatusCode::OK,
                            Json(json!({
                                "choices": [{
                                    "message": {
                                        "content": json!({
                                            "peer": "claude-webgl-9419",
                                            "explicit_address": true,
                                            "cleaned_body": "check whether the frame rate improved",
                                            "reason": "Semantic match for 3D pilot review session"
                                        }).to_string()
                                    }
                                }]
                            })),
                        ),
                        "hallucinated" => (
                            StatusCode::OK,
                            Json(json!({
                                "choices": [{
                                    "message": {
                                        "content": json!({
                                            "peer": "nonexistent-peer-0000",
                                            "explicit_address": true,
                                            "cleaned_body": "should be ignored",
                                            "reason": "hallucinated"
                                        }).to_string()
                                    }
                                }]
                            })),
                        ),
                        "timeout" => {
                            tokio::time::sleep(Duration::from_millis(350)).await;
                            (
                                StatusCode::OK,
                                Json(json!({ "choices": [] })),
                            )
                        }
                        _ => (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            Json(json!({ "error": "upstream failure" })),
                        ),
                    }
                },
            ),
        )
        .with_state(llm_state.clone());

    let llm_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let llm_addr = llm_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(llm_listener, mock_llm).await.unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let mut config = test_config(&tmp, Some("llm-dispatch-secret"), TtsProviderKind::None);
    config.dispatch_llm_url = Some(format!("http://{llm_addr}/v1"));
    config.dispatch_llm_model = Some("test-router-model".to_string());
    config.dispatch_llm_api_key = Some("llm-test-key".to_string());
    config.dispatch_llm_timeout_ms = 120;

    let state = AppState::from_config(config)
        .unwrap()
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    for (peer, harness, project, title) in [
        ("agy-main-ws", HarnessKind::Agy, "workspace", "Main Antigravity"),
        ("agy-voxloop-c658", HarnessKind::Agy, "voxloop", "VoxLoop"),
        ("claude-webgl-9419", HarnessKind::Claude, "webgl-engine", "Graphics Mesh Inspector"),
    ] {
        let resp = client
            .post(format!("{base}/sessions/register"))
            .header(header::AUTHORIZATION, "Bearer llm-dispatch-secret")
            .json(&RegisterSessionRequest {
                peer: peer.to_string(),
                harness,
                host: "dev-box".to_string(),
                project: project.to_string(),
                title: Some(title.to_string()),
                nickname: None,
                listening: true,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
    }

    // Configure default fallback target = Main Antigravity
    let _: DispatchConfigResponse = client
        .put(format!("{base}/dispatch/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateDispatchConfigRequest {
            default_target: Some("Main Antigravity".to_string()),
            friendly_names_enabled: None,
            session_nickname: None,
            session_order: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // 1. High-confidence Stage-1 match skips LLM completely (0 HTTP calls)
    let stage1_resp: DispatchMatchResponse = client
        .post(format!("{base}/dispatch/match"))
        .header("sec-fetch-site", "same-origin")
        .json(&DispatchMatchRequest {
            transcript: "Yo box loop, send me a test".to_string(),
            active_notify_peer: None,
            active_notify_age_secs: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        stage1_resp.matched.as_ref().unwrap().session.peer,
        "agy-voxloop-c658"
    );
    assert!(stage1_resp.explicit_address);
    assert_eq!(stage1_resp.routed_by.as_deref(), Some("rules"));
    assert_eq!(llm_state.calls.load(Ordering::SeqCst), 0);

    // 2. Semantic transcript invokes Stage-2 LLM, validates allow-list, and forwards active_notify_peer
    let semantic_resp: DispatchMatchResponse = client
        .post(format!("{base}/dispatch/match"))
        .header("sec-fetch-site", "same-origin")
        .json(&DispatchMatchRequest {
            transcript: "ask the 3D pilot review session if frame rate improved".to_string(),
            active_notify_peer: Some("agy-voxloop-c658".to_string()),
            active_notify_age_secs: Some(12),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(llm_state.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        semantic_resp.matched.as_ref().unwrap().session.peer,
        "claude-webgl-9419"
    );
    assert!(semantic_resp.explicit_address);
    assert_eq!(semantic_resp.routed_by.as_deref(), Some("llm"));
    assert_eq!(
        semantic_resp.cleaned_body,
        "check whether the frame rate improved"
    );
    {
        let prompts = llm_state.captured_prompts.lock().unwrap();
        let user_msg = prompts[0]["messages"][1]["content"].as_str().unwrap();
        assert!(user_msg.contains("agy-voxloop-c658"));
        assert!(user_msg.contains("\"active_notify_age_secs\":12"));
    }

    // 3. Hallucinated peer outside allow-list is rejected; falls back cleanly to default target
    *llm_state.mode.lock().unwrap() = "hallucinated".to_string();
    let hallucinated_resp: DispatchMatchResponse = client
        .post(format!("{base}/dispatch/match"))
        .header("sec-fetch-site", "same-origin")
        .json(&DispatchMatchRequest {
            transcript: "Check the nightly pipeline status".to_string(),
            active_notify_peer: None,
            active_notify_age_secs: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        hallucinated_resp.matched.as_ref().unwrap().session.peer,
        "agy-main-ws"
    );
    assert!(!hallucinated_resp.explicit_address);
    assert_eq!(hallucinated_resp.routed_by.as_deref(), Some("default"));

    // 4. Timeout falls back cleanly without failing the HTTP request
    *llm_state.mode.lock().unwrap() = "timeout".to_string();
    let timeout_resp: DispatchMatchResponse = client
        .post(format!("{base}/dispatch/match"))
        .header("sec-fetch-site", "same-origin")
        .json(&DispatchMatchRequest {
            transcript: "Run a quick sanity check".to_string(),
            active_notify_peer: None,
            active_notify_age_secs: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        timeout_resp.matched.as_ref().unwrap().session.peer,
        "agy-main-ws"
    );
    assert!(!timeout_resp.explicit_address);
    assert_eq!(timeout_resp.routed_by.as_deref(), Some("default"));

    // 5. Upstream 500 error falls back cleanly too
    *llm_state.mode.lock().unwrap() = "error".to_string();
    let error_resp: DispatchMatchResponse = client
        .post(format!("{base}/dispatch/match"))
        .header("sec-fetch-site", "same-origin")
        .json(&DispatchMatchRequest {
            transcript: "Summarize recent changes".to_string(),
            active_notify_peer: None,
            active_notify_age_secs: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        error_resp.matched.as_ref().unwrap().session.peer,
        "agy-main-ws"
    );
    assert!(!error_resp.explicit_address);
    assert_eq!(error_resp.routed_by.as_deref(), Some("default"));
}

// ---------------------------------------------------------------------------
// 16. Per-Session Voice Overrides Persistence, Precedence & last_voice_id
// ---------------------------------------------------------------------------

#[tokio::test]
async fn per_session_voice_override_persistence_precedence_and_last_voice_id() {
    let tmp = TempDir::new().unwrap();
    let mut config = test_config(&tmp, None, TtsProviderKind::None);
    config.default_voice = Some("bm_george".to_string());
    let state = AppState::from_config(config)
        .unwrap()
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    // Register two standalone sessions
    for (peer, project, title) in [
        ("agy-voxloop-c658", "voxloop", "VoxLoop"),
        ("claude-main-ws", "workspace", "Main Claude"),
    ] {
        let resp = client
            .post(format!("{base}/sessions/register"))
            .json(&RegisterSessionRequest {
                peer: peer.to_string(),
                harness: HarnessKind::Agy,
                host: "dev-box".to_string(),
                project: project.to_string(),
                title: Some(title.to_string()),
                nickname: None,
                listening: true,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
    }

    // Reject empty peer with 400 Bad Request
    let bad = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            default_voice: None,
            intro_voice: None,
            voice_speed: None,
            model_id: None,
            session_voice: Some(SessionVoiceUpdate {
                peer: "   ".to_string(),
                voice_id: Some("bf_emma".to_string()),
            }),
            session_speed: None,
            pause_preset: None,
            preferred_voice_provider: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

    // 1. Without override, req.voice_id beats default_voice, and default_voice beats deterministic
    let mut req_explicit = sample_create_req(MessageMode::Notify, "From agent flag.");
    req_explicit.agent_peer = "agy-voxloop-c658".to_string();
    req_explicit.voice_id = Some("am_michael".to_string());
    let msg1: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&req_explicit)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(msg1.message.voice_id, "am_michael");

    let mut req_default = sample_create_req(MessageMode::Notify, "From server default.");
    req_default.agent_peer = "claude-main-ws".to_string();
    req_default.voice_id = None;
    let msg2: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&req_default)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(msg2.message.voice_id, "bm_george");

    // GET /sessions reports last_voice_id populated from SQLite messages
    let sessions_before: Vec<RoutableSession> = client
        .get(format!("{base}/sessions"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let vi = sessions_before
        .iter()
        .find(|s| s.peer == "agy-voxloop-c658")
        .unwrap();
    assert_eq!(vi.last_voice_id.as_deref(), Some("am_michael"));
    let mc = sessions_before
        .iter()
        .find(|s| s.peer == "claude-main-ws")
        .unwrap();
    assert_eq!(mc.last_voice_id.as_deref(), Some("bm_george"));

    // 2. Set per-session voice override for agy-voxloop-c658 -> persists in GET /voices
    let updated: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            default_voice: None,
            intro_voice: None,
            voice_speed: None,
            model_id: None,
            session_voice: Some(SessionVoiceUpdate {
                peer: "agy-voxloop-c658".to_string(),
                voice_id: Some("bf_isabella".to_string()),
            }),
            session_speed: None,
            pause_preset: None,
            preferred_voice_provider: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        updated
            .session_voices
            .get("agy-voxloop-c658")
            .map(String::as_str),
        Some("bf_isabella")
    );

    let catalog: VoicesCatalogResponse = client
        .get(format!("{base}/voices"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        catalog
            .session_voices
            .get("agy-voxloop-c658")
            .map(String::as_str),
        Some("bf_isabella")
    );

    // 3. Per-session override has HIGHEST priority: beats even req.voice_id ("am_michael")!
    let msg3: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&req_explicit)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(msg3.message.voice_id, "bf_isabella");

    // GET /sessions now reflects the latest voice_id ("bf_isabella")
    let sessions_after: Vec<RoutableSession> = client
        .get(format!("{base}/sessions"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let vi_after = sessions_after
        .iter()
        .find(|s| s.peer == "agy-voxloop-c658")
        .unwrap();
    assert_eq!(vi_after.last_voice_id.as_deref(), Some("bf_isabella"));

    // 4. Clearing override via "auto" removes it and reverts precedence cleanly
    let cleared: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            default_voice: None,
            intro_voice: None,
            voice_speed: None,
            model_id: None,
            session_voice: Some(SessionVoiceUpdate {
                peer: "agy-voxloop-c658".to_string(),
                voice_id: Some("auto".to_string()),
            }),
            session_speed: None,
            pause_preset: None,
            preferred_voice_provider: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(cleared.session_voices.is_empty());

    let msg4: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&req_explicit)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(msg4.message.voice_id, "am_michael");
}

// ---------------------------------------------------------------------------
// 17. Optional Friendly Agent Callsigns: Auto-Assign, Overrides, Self-Rename & Intro TTS
// ---------------------------------------------------------------------------

#[tokio::test]
async fn friendly_agent_callsigns_auto_assign_override_self_rename_intro_and_toggle() {
    use std::collections::HashSet;

    let captured_inputs: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let captured_clone = Arc::clone(&captured_inputs);
    let wav_response = Arc::new(make_silent_wav_16k(3200));
    let wav_clone = Arc::clone(&wav_response);

    let mock_tts = Router::new().route(
        "/v1/audio/speech",
        post(move |Json(body): Json<Value>| {
            let log = Arc::clone(&captured_clone);
            let bytes = Arc::clone(&wav_clone);
            async move {
                let voice = body["voice"].as_str().unwrap_or("").to_string();
                let input = body["input"].as_str().unwrap_or("").to_string();
                log.lock().unwrap().push((voice, input));
                ([(header::CONTENT_TYPE, "audio/wav")], bytes.as_ref().clone())
            }
        }),
    );

    let tts_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tts_addr = tts_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(tts_listener, mock_tts).await.unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let mut config = test_config(&tmp, None, TtsProviderKind::OpenaiCompat);
    config.default_voice = Some("nova_warm".to_string());
    config.intro_voice = Some("atlas_deep".to_string());

    let store = Store::open(&config.db_path(), &config.audio_dir()).unwrap();
    let tts: Arc<dyn TtsProvider> = Arc::new(OpenAiCompatProvider::new(
        format!("http://{tts_addr}"),
        None,
        "mock-tts",
        Some("nova_warm".to_string()),
    ));
    let stt = Arc::new(SttService::new(&config));
    let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone()).unwrap();
    let state = AppState::with_components(config, store, Some(tts), stt, push)
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    // Find two distinct peer IDs that hash to the SAME pool name to verify collision-free assignment
    let peer_a = "agy-alpha-0001".to_string();
    let target_name = deterministic_friendly_name_for_peer(&peer_a);
    let peer_b = (2..500)
        .map(|i| format!("claude-beta-{i:04}"))
        .find(|p| deterministic_friendly_name_for_peer(p) == target_name)
        .expect("should find colliding peer in 24-name pool");
    let peer_c = "opencode-gamma-0003".to_string();

    for (peer, harness, project, title) in [
        (peer_a.as_str(), HarnessKind::Agy, "alpha-app", "Alpha App"),
        (peer_b.as_str(), HarnessKind::Claude, "beta-api", "Beta API"),
        (peer_c.as_str(), HarnessKind::Opencode, "gamma-cli", "Gamma CLI"),
    ] {
        let resp = client
            .post(format!("{base}/sessions/register"))
            .json(&RegisterSessionRequest {
                peer: peer.to_string(),
                harness,
                host: "dev-box".to_string(),
                project: project.to_string(),
                title: Some(title.to_string()),
                nickname: None,
                listening: true,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
    }

    // 1. Default state: friendly_names_enabled == false -> no auto-assigned nicknames
    let cfg0: DispatchConfigResponse = client
        .get(format!("{base}/dispatch/config"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!cfg0.friendly_names_enabled);
    assert!(cfg0.session_nicknames.is_empty());

    let sessions_off: Vec<RoutableSession> = client
        .get(format!("{base}/sessions"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sessions_off.len(), 3);
    assert!(sessions_off.iter().all(|s| s.nickname.is_none()));

    // 2. Toggle friendly_names_enabled = true -> distinct collision-free pool names assigned
    let cfg_on: DispatchConfigResponse = client
        .put(format!("{base}/dispatch/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateDispatchConfigRequest {
            default_target: None,
            friendly_names_enabled: Some(true),
            session_nickname: None,
            session_order: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(cfg_on.friendly_names_enabled);

    let sessions_on: Vec<RoutableSession> = client
        .get(format!("{base}/sessions"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let assigned: Vec<String> = sessions_on
        .iter()
        .map(|s| s.nickname.clone().expect("expected auto-assigned nickname"))
        .collect();
    for name in &assigned {
        assert!(
            FRIENDLY_AGENT_NAMES.contains(&name.as_str()),
            "unexpected pool name: {name}"
        );
    }
    let unique: HashSet<&str> = assigned.iter().map(String::as_str).collect();
    assert_eq!(
        unique.len(),
        3,
        "colliding peers must get distinct names, got: {assigned:?}"
    );

    // 3. Manual session_nickname override beats auto-assignment and routes + announces in intro TTS
    let bad_nick = client
        .put(format!("{base}/dispatch/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateDispatchConfigRequest {
            default_target: None,
            friendly_names_enabled: None,
            session_nickname: Some(SessionNicknameUpdate {
                peer: "   ".to_string(),
                nickname: Some("Maya".to_string()),
            }),
            session_order: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(bad_nick.status(), StatusCode::BAD_REQUEST);

    let cfg_override: DispatchConfigResponse = client
        .put(format!("{base}/dispatch/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateDispatchConfigRequest {
            default_target: None,
            friendly_names_enabled: None,
            session_nickname: Some(SessionNicknameUpdate {
                peer: peer_b.clone(),
                nickname: Some("  Maya  ".to_string()),
            }),
            session_order: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(cfg_override.friendly_names_enabled);
    assert_eq!(
        cfg_override.session_nicknames.get(&peer_b).map(String::as_str),
        Some("Maya")
    );

    let sessions_overridden: Vec<RoutableSession> = client
        .get(format!("{base}/sessions"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        sessions_overridden
            .iter()
            .find(|s| s.peer == peer_b)
            .and_then(|s| s.nickname.as_deref()),
        Some("Maya")
    );

    // Routing by nickname works immediately
    let route_maya: DispatchMatchResponse = client
        .post(format!("{base}/dispatch/match"))
        .header("sec-fetch-site", "same-origin")
        .json(&DispatchMatchRequest {
            transcript: "Hey Maya, check the migration".to_string(),
            active_notify_peer: None,
            active_notify_age_secs: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        route_maya.matched.as_ref().unwrap().session.peer,
        peer_b
    );
    assert!(route_maya.explicit_address);
    assert_eq!(route_maya.cleaned_body, "check the migration");

    // POST /messages sets sender_nickname="Maya" and announces "New message from Maya." in intro TTS
    let mut msg_maya_req = sample_create_req(MessageMode::Notify, "Migration finished.");
    msg_maya_req.agent_peer = peer_b.clone();
    msg_maya_req.session_title = Some("Beta API".to_string());
    let created_maya: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&msg_maya_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(created_maya.message.sender_nickname.as_deref(), Some("Maya"));
    let _ = wait_for_message_audio(&client, &base, &created_maya.message.id).await;
    {
        let calls = captured_inputs.lock().unwrap();
        assert!(
            calls
                .iter()
                .any(|(v, t)| v == "atlas_deep" && t == "New message from Maya."),
            "expected 'New message from Maya.' intro call, got: {calls:?}"
        );
    }

    // 4. Agent self-rename via req.nickname ("Scotty") beats stale UI override immediately!
    let mut msg_scotty_req = sample_create_req(MessageMode::Notify, "I am Scotty now.");
    msg_scotty_req.agent_peer = peer_b.clone();
    msg_scotty_req.nickname = Some("Scotty".to_string());
    let created_scotty: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&msg_scotty_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        created_scotty.message.sender_nickname.as_deref(),
        Some("Scotty")
    );
    let _ = wait_for_message_audio(&client, &base, &created_scotty.message.id).await;
    {
        let calls = captured_inputs.lock().unwrap();
        assert!(
            calls
                .iter()
                .any(|(v, t)| v == "atlas_deep" && t == "New message from Scotty."),
            "expected 'New message from Scotty.' intro call, got: {calls:?}"
        );
    }

    // Sessions list and routing both immediately reflect "Scotty"
    let sessions_scotty: Vec<RoutableSession> = client
        .get(format!("{base}/sessions"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        sessions_scotty
            .iter()
            .find(|s| s.peer == peer_b)
            .and_then(|s| s.nickname.as_deref()),
        Some("Scotty")
    );
    let route_scotty: DispatchMatchResponse = client
        .post(format!("{base}/dispatch/match"))
        .header("sec-fetch-site", "same-origin")
        .json(&DispatchMatchRequest {
            transcript: "Hey Scotty, beam up the logs".to_string(),
            active_notify_peer: None,
            active_notify_age_secs: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        route_scotty.matched.as_ref().unwrap().session.peer,
        peer_b
    );
    assert!(route_scotty.explicit_address);

    // 5. Clearing via "auto" resets session back to auto-assigned pool name
    let cfg_reset: DispatchConfigResponse = client
        .put(format!("{base}/dispatch/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateDispatchConfigRequest {
            default_target: None,
            friendly_names_enabled: None,
            session_nickname: Some(SessionNicknameUpdate {
                peer: peer_b.clone(),
                nickname: Some("auto".to_string()),
            }),
            session_order: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(cfg_reset.session_nicknames.is_empty());

    // 6. Toggling friendly_names_enabled back to false disables auto-assigned names and restores title intro
    let cfg_off: DispatchConfigResponse = client
        .put(format!("{base}/dispatch/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateDispatchConfigRequest {
            default_target: None,
            friendly_names_enabled: Some(false),
            session_nickname: None,
            session_order: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!cfg_off.friendly_names_enabled);

    let sessions_off_again: Vec<RoutableSession> = client
        .get(format!("{base}/sessions"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        sessions_off_again.iter().all(|s| s.nickname.is_none()),
        "expected no auto-assigned names once toggled off: {sessions_off_again:?}"
    );

    let mut msg_off_req = sample_create_req(MessageMode::Notify, "Back to session titles.");
    msg_off_req.agent_peer = peer_a.clone();
    msg_off_req.session_title = Some("Alpha App".to_string());
    let created_off: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&msg_off_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(created_off.message.sender_nickname, None);
    let _ = wait_for_message_audio(&client, &base, &created_off.message.id).await;
    {
        let calls = captured_inputs.lock().unwrap();
        assert!(
            calls
                .iter()
                .any(|(v, t)| v == "atlas_deep" && t == "New message from Alpha App."),
            "expected title-based intro when friendly names disabled, got: {calls:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// 19. Configurable Pause Preset: Default, Validation, Forwarding & Cache Isolation
// ---------------------------------------------------------------------------

#[tokio::test]
async fn pause_preset_config_validation_upstream_forwarding_and_cache_isolation() {

    let captured_bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let captured_clone = Arc::clone(&captured_bodies);

    let mock_tts = Router::new()
        .route(
            "/v1/audio/voices",
            get(|| async {
                Json(json!({
                    "voices": [
                        {
                            "id": "nova_warm",
                            "label": "Nova Warm",
                            "description": "Warm voice",
                            "accent": "American",
                            "gender": "Female"
                        }
                    ]
                }))
            }),
        )
        .route(
            "/v1/audio/speech",
            post(move |Json(body): Json<Value>| {
                let log = Arc::clone(&captured_clone);
                async move {
                    let preset = body
                        .get("pause_preset")
                        .and_then(|v| v.as_str())
                        .unwrap_or("missing")
                        .to_string();
                    log.lock().unwrap().push(body);
                    (
                        [(header::CONTENT_TYPE, "audio/ogg;codecs=opus")],
                        format!("OggS-PAUSE-{preset}").into_bytes(),
                    )
                }
            }),
        );

    let tts_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tts_addr = tts_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(tts_listener, mock_tts).await.unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let mut config = test_config(&tmp, None, TtsProviderKind::OpenaiCompat);
    config.default_voice = Some("nova_warm".to_string());
    let store = Store::open(&config.db_path(), &config.audio_dir()).unwrap();
    let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone()).unwrap();
    let stt = Arc::new(SttService::new(&config));
    let tts: Arc<dyn TtsProvider> = Arc::new(OpenAiCompatProvider::new(
        format!("http://{tts_addr}"),
        None,
        "qwen3-tts",
        Some("nova_warm".to_string()),
    ));
    let state = AppState::with_components(config, store.clone(), Some(tts), stt, push)
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    // 1. GET /voices defaults to "off" when unset in kv_settings
    let initial: VoicesCatalogResponse = client
        .get(format!("{base}/voices"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(initial.pause_preset.as_deref(), Some("off"));
    assert_eq!(store.get_setting("tts_pause_preset").unwrap(), None);

    // 2. PUT /voices/config rejects invalid pause_preset strings with 400 Bad Request
    for invalid in ["", "   ", "turbo", "auto", "fast"] {
        let resp = client
            .put(format!("{base}/voices/config"))
            .header("sec-fetch-site", "same-origin")
            .json(&UpdateVoiceConfigRequest {
                default_voice: None,
                intro_voice: None,
                voice_speed: None,
                model_id: None,
                session_voice: None,
                session_speed: None,
                pause_preset: Some(invalid.to_string()),
                preferred_voice_provider: None,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "expected 400 for invalid pause_preset '{invalid}'"
        );
    }
    assert_eq!(store.get_setting("tts_pause_preset").unwrap(), None);

    // 3. Preview under default "off" forwards pause_preset="off"
    let phrase = "First sentence. Second sentence.";
    let preview_default: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "nova_warm".to_string(),
            text: Some(phrase.to_string()),
            model_id: None,
            pause_preset: None,
            speed: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!preview_default.cached);
    {
        let bodies = captured_bodies.lock().unwrap();
        assert_eq!(bodies.len(), 1);
        assert_eq!(bodies[0]["pause_preset"], "off");
    }

    // 4. Switch through brisk -> studio -> balanced; verify persistence, upstream body, and distinct cache URLs
    let mut preview_urls = HashMap::new();
    preview_urls.insert("off".to_string(), preview_default.audio_url.clone());

    for (raw_preset, canonical) in [
        ("BRISK", "brisk"),
        ("studio", "studio"),
        ("balanced", "balanced"),
    ] {
        let updated: VoicesCatalogResponse = client
            .put(format!("{base}/voices/config"))
            .header("sec-fetch-site", "same-origin")
            .json(&UpdateVoiceConfigRequest {
                default_voice: None,
                intro_voice: None,
                voice_speed: None,
                model_id: None,
                session_voice: None,
                session_speed: None,
                pause_preset: Some(raw_preset.to_string()),
                preferred_voice_provider: None,
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(updated.pause_preset.as_deref(), Some(canonical));
        assert_eq!(
            store.get_setting("tts_pause_preset").unwrap().as_deref(),
            Some(canonical)
        );

        let fetched: VoicesCatalogResponse = client
            .get(format!("{base}/voices"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(fetched.pause_preset.as_deref(), Some(canonical));

        let preview: VoicePreviewResponse = client
            .post(format!("{base}/voices/preview"))
            .header("sec-fetch-site", "same-origin")
            .json(&VoicePreviewRequest {
                voice_id: "nova_warm".to_string(),
                text: Some(phrase.to_string()),
                model_id: None,
                pause_preset: None,
                speed: None,
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(
            !preview.cached,
            "switching to {canonical} must miss previous preset caches"
        );
        preview_urls.insert(canonical.to_string(), preview.audio_url.clone());

        let audio_bytes = client
            .get(format!("http://{addr}{}", preview.audio_url))
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        assert_eq!(
            audio_bytes.as_ref(),
            format!("OggS-PAUSE-{canonical}").as_bytes()
        );
    }

    // All 4 presets must have produced 4 distinct cached audio URLs
    let unique_urls: std::collections::HashSet<&String> = preview_urls.values().collect();
    assert_eq!(unique_urls.len(), 4, "urls: {preview_urls:?}");

    // Verify all 4 upstream calls carried the exact preset
    {
        let bodies = captured_bodies.lock().unwrap();
        let presets: Vec<&str> = bodies
            .iter()
            .map(|b| b["pause_preset"].as_str().unwrap())
            .collect();
        assert_eq!(presets, vec!["off", "brisk", "studio", "balanced"]);
    }

    // 5. Explicit pause_preset override on POST /voices/preview hits "studio" cache cleanly and rejects invalid
    let override_hit: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "nova_warm".to_string(),
            text: Some(phrase.to_string()),
            model_id: None,
            pause_preset: Some("studio".to_string()),
            speed: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(override_hit.cached);
    assert_eq!(override_hit.audio_url, preview_urls["studio"]);

    let bad_preview = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "nova_warm".to_string(),
            text: Some(phrase.to_string()),
            model_id: None,
            pause_preset: Some("nonsense".to_string()),
            speed: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(bad_preview.status(), StatusCode::BAD_REQUEST);

    // 6. POST /messages respects active pause_preset ("balanced" -> switch to "studio") and isolates cache
    let msg_phrase = "Deployment done. Ready for checks.";
    let msg_bal: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&sample_create_req(MessageMode::Notify, msg_phrase))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ready_bal = wait_for_message_audio(&client, &base, &msg_bal.message.id).await;
    let url_bal = ready_bal.audio_url.expect("expected balanced audio_url");

    let _: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            default_voice: None,
            intro_voice: None,
            voice_speed: None,
            model_id: None,
            session_voice: None,
            session_speed: None,
            pause_preset: Some("studio".to_string()),
            preferred_voice_provider: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let msg_stu: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&sample_create_req(MessageMode::Notify, msg_phrase))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        msg_stu.message.audio_url.is_none(),
        "switching to studio must not serve cached balanced audio"
    );
    let ready_stu = wait_for_message_audio(&client, &base, &msg_stu.message.id).await;
    let url_stu = ready_stu.audio_url.expect("expected studio audio_url");
    assert_ne!(url_bal, url_stu);

    {
        let bodies = captured_bodies.lock().unwrap();
        assert_eq!(bodies.len(), 6);
        assert_eq!(bodies[4]["pause_preset"], "balanced");
        assert_eq!(bodies[5]["pause_preset"], "studio");
    }
}

// ---------------------------------------------------------------------------
// 20. CompositeTtsProvider: Local Qwen (OpenAI-compat) + Google Cloud Chirp 3: HD
// ---------------------------------------------------------------------------

#[tokio::test]
async fn composite_tts_merges_catalog_routes_voices_and_isolates_caches() {

    let qwen_active_model: Arc<Mutex<String>> = Arc::new(Mutex::new("qwen3-tts-0.6b".to_string()));
    let qwen_calls: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let google_calls: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));

    // 1. Mock OpenAI-compat (local Qwen3-TTS) backend
    let active_for_voices = Arc::clone(&qwen_active_model);
    let active_for_switch = Arc::clone(&qwen_active_model);
    let qwen_calls_clone = Arc::clone(&qwen_calls);
    let mock_qwen = Router::new()
        .route(
            "/v1/audio/voices",
            get(move || {
                let active = Arc::clone(&active_for_voices);
                async move {
                    let current = active.lock().unwrap().clone();
                    Json(json!({
                        "active_model": current,
                        "models": [
                            {
                                "id": "qwen3-tts-0.6b",
                                "label": "0.6B Fast",
                                "description": "Fast local Qwen3-TTS"
                            },
                            {
                                "id": "qwen3-tts-1.7b",
                                "label": "1.7B Rich",
                                "description": "Higher expressiveness local Qwen3-TTS"
                            }
                        ],
                        "voices": [
                            {
                                "id": "uk_london_male",
                                "label": "London Male",
                                "description": "Local British male voice",
                                "accent": "British",
                                "gender": "Male"
                            },
                            {
                                "id": "nova_warm",
                                "label": "Nova Warm",
                                "description": "Local warm American female voice",
                                "accent": "American",
                                "gender": "Female"
                            }
                        ]
                    }))
                }
            }),
        )
        .route(
            "/v1/audio/model",
            post(move |Json(body): Json<Value>| {
                let active = Arc::clone(&active_for_switch);
                async move {
                    let next = body["model_id"].as_str().unwrap_or("qwen3-tts-0.6b").to_string();
                    *active.lock().unwrap() = next.clone();
                    Json(json!({ "active_model": next }))
                }
            }),
        )
        .route(
            "/v1/audio/speech",
            post(move |Json(body): Json<Value>| {
                let log = Arc::clone(&qwen_calls_clone);
                async move {
                    let model = body["model"].as_str().unwrap_or("unknown").to_string();
                    let voice = body["voice"].as_str().unwrap_or("unknown").to_string();
                    log.lock().unwrap().push(body);
                    (
                        [(header::CONTENT_TYPE, "audio/ogg;codecs=opus")],
                        format!("QWEN-OPUS:{model}:{voice}").into_bytes(),
                    )
                }
            }),
        );

    let qwen_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let qwen_addr = qwen_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(qwen_listener, mock_qwen).await.unwrap();
    });

    // 2. Mock Google Cloud Chirp 3: HD backend
    let google_calls_clone = Arc::clone(&google_calls);
    let mock_google = Router::new().route(
        "/v1/text:synthesize",
        post(move |Json(body): Json<Value>| {
            let log = Arc::clone(&google_calls_clone);
            async move {
                let voice = body["voice"]["name"].as_str().unwrap_or("unknown").to_string();
                log.lock().unwrap().push(body);
                let payload = format!("CHIRP-OPUS:{voice}");
                let b64 = base64::engine::general_purpose::STANDARD.encode(payload.as_bytes());
                Json(json!({ "audioContent": b64 }))
            }
        }),
    );

    let google_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let google_addr = google_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(google_listener, mock_google).await.unwrap();
    });

    // 3. Wire CompositeTtsProvider into full server router
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, None, TtsProviderKind::OpenaiCompat);
    let store = Store::open(&config.db_path(), &config.audio_dir()).unwrap();
    let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone()).unwrap();
    let stt = Arc::new(SttService::new(&config));
    let primary: Arc<dyn TtsProvider> = Arc::new(OpenAiCompatProvider::new(
        format!("http://{qwen_addr}"),
        None,
        "qwen3-tts-0.6b",
        Some("uk_london_male".to_string()),
    ));
    let secondary: Arc<dyn TtsProvider> = Arc::new(GoogleChirpProvider::new(
        format!("http://{google_addr}"),
        GoogleTtsAuth::ApiKey("test-google-key".to_string()),
        None,
        "en-GB-Chirp3-HD-Charon",
        "en-US",
    ));
    let composite: Arc<dyn TtsProvider> = Arc::new(CompositeTtsProvider::new(primary, secondary));

    let state = AppState::with_components(config, store, Some(composite), stt, push)
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    // GET /config exposes composite provider name
    let cfg: ServerConfigInfo = client
        .get(format!("{base}/config"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cfg.tts_provider, "openai_compat+google_chirp");

    // GET /voices merges 2 Qwen + 120 Google Chirp voices (4 locales × 30 speakers fallback)
    // and preserves primary models & pause_preset
    let catalog: VoicesCatalogResponse = client
        .get(format!("{base}/voices"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(catalog.tts_provider, "openai_compat+google_chirp");
    assert_eq!(catalog.active_model.as_deref(), Some("qwen3-tts-0.6b"));
    assert_eq!(catalog.models.len(), 2);
    assert_eq!(catalog.pause_preset.as_deref(), Some("off"));
    assert_eq!(catalog.voices.len(), 2 + 120);
    assert!(catalog.voices.iter().any(|v| v.id == "uk_london_male"));
    assert!(catalog.voices.iter().any(|v| v.id == "en-GB-Chirp3-HD-Achernar"));
    assert!(catalog.voices.iter().any(|v| v.id == "nl-NL-Chirp3-HD-Sulafat"));
    let charon = catalog
        .voices
        .iter()
        .find(|v| v.id == "en-GB-Chirp3-HD-Charon")
        .expect("expected Charon Chirp 3 HD preset");
    assert!(charon.label.contains("Chirp 3 HD"));
    assert!(charon.description.contains("Chirp 3 HD"));

    // Preview Chirp voice even when passing Qwen's non-active model_id & pause_preset ->
    // routes strictly to Google Chirp (never 409, zero Qwen calls)
    let phrase = "Staging checks passed cleanly.";
    let chirp_preview: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "en-GB-Chirp3-HD-Charon".to_string(),
            text: Some(phrase.to_string()),
            model_id: Some("qwen3-tts-1.7b".to_string()),
            pause_preset: Some("studio".to_string()),
            speed: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!chirp_preview.cached);
    let chirp_audio = client
        .get(format!("http://{addr}{}", chirp_preview.audio_url))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(chirp_audio.as_ref(), b"CHIRP-OPUS:en-GB-Chirp3-HD-Charon");
    assert_eq!(google_calls.lock().unwrap().len(), 1);
    assert_eq!(qwen_calls.lock().unwrap().len(), 0);

    // Preview Qwen voice with non-active model_id still returns 409 Conflict
    let qwen_conflict = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "uk_london_male".to_string(),
            text: Some(phrase.to_string()),
            model_id: Some("qwen3-tts-1.7b".to_string()),
            pause_preset: None,
            speed: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(qwen_conflict.status(), StatusCode::CONFLICT);
    assert_eq!(qwen_calls.lock().unwrap().len(), 0);

    // Preview Qwen voice with active model routes strictly to Qwen mock server
    let qwen_preview_06b: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "uk_london_male".to_string(),
            text: Some(phrase.to_string()),
            model_id: None,
            pause_preset: None,
            speed: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!qwen_preview_06b.cached);
    let qwen_audio_06b = client
        .get(format!("http://{addr}{}", qwen_preview_06b.audio_url))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(
        qwen_audio_06b.as_ref(),
        b"QWEN-OPUS:qwen3-tts-0.6b:uk_london_male"
    );
    assert_eq!(qwen_calls.lock().unwrap().len(), 1);
    assert_eq!(qwen_calls.lock().unwrap()[0]["pause_preset"], "off");
    assert_eq!(google_calls.lock().unwrap().len(), 1);

    // Switch Qwen live model to 1.7B AND change pause_preset to "brisk"
    let switched: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            default_voice: None,
            intro_voice: None,
            voice_speed: None,
            model_id: Some("qwen3-tts-1.7b".to_string()),
            session_voice: None,
            session_speed: None,
            pause_preset: Some("brisk".to_string()),
            preferred_voice_provider: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(switched.active_model.as_deref(), Some("qwen3-tts-1.7b"));
    assert_eq!(switched.pause_preset.as_deref(), Some("brisk"));

    // Chirp preview for the original "studio" preset MUST stay warm across Qwen model switch (zero extra Google calls!)
    let chirp_cached: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "en-GB-Chirp3-HD-Charon".to_string(),
            text: Some(phrase.to_string()),
            model_id: None,
            pause_preset: Some("studio".to_string()),
            speed: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        chirp_cached.cached,
        "Chirp cache must stay warm across Qwen model switches for the same pause_preset"
    );
    assert_eq!(chirp_cached.audio_url, chirp_preview.audio_url);
    assert_eq!(google_calls.lock().unwrap().len(), 1);

    // Chirp preview under the newly saved "brisk" pause_preset isolates its cache cleanly
    let chirp_brisk: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "en-GB-Chirp3-HD-Charon".to_string(),
            text: Some(phrase.to_string()),
            model_id: None,
            pause_preset: None,
            speed: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !chirp_brisk.cached,
        "Chirp cache must isolate distinct pause presets"
    );
    assert_ne!(chirp_brisk.audio_url, chirp_preview.audio_url);
    assert_eq!(google_calls.lock().unwrap().len(), 2);

    // Qwen preview MUST miss the 0.6B/studio cache and synthesize under 1.7B/brisk
    let qwen_preview_17b: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "uk_london_male".to_string(),
            text: Some(phrase.to_string()),
            model_id: None,
            pause_preset: None,
            speed: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!qwen_preview_17b.cached);
    assert_ne!(qwen_preview_17b.audio_url, qwen_preview_06b.audio_url);
    assert_eq!(qwen_calls.lock().unwrap().len(), 2);
    assert_eq!(qwen_calls.lock().unwrap()[1]["model"], "qwen3-tts-1.7b");
    assert_eq!(qwen_calls.lock().unwrap()[1]["pause_preset"], "brisk");

    // POST /messages routes Chirp voice -> Google mock and Qwen voice -> Qwen mock
    let mut chirp_msg_req = sample_create_req(MessageMode::Notify, "Chirp message body.");
    chirp_msg_req.voice_id = Some("nl-NL-Chirp3-HD-Kore".to_string());
    let chirp_msg: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&chirp_msg_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let chirp_ready = wait_for_message_audio(&client, &base, &chirp_msg.message.id).await;
    let chirp_msg_bytes = client
        .get(format!("http://{addr}{}", chirp_ready.audio_url.unwrap()))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(chirp_msg_bytes.as_ref(), b"CHIRP-OPUS:nl-NL-Chirp3-HD-Kore");
    assert_eq!(google_calls.lock().unwrap().len(), 3);
    assert_eq!(qwen_calls.lock().unwrap().len(), 2);

    let mut qwen_msg_req = sample_create_req(MessageMode::Notify, "Qwen message body.");
    qwen_msg_req.voice_id = Some("uk_london_male".to_string());
    let qwen_msg: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&qwen_msg_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let qwen_ready = wait_for_message_audio(&client, &base, &qwen_msg.message.id).await;
    let qwen_msg_bytes = client
        .get(format!("http://{addr}{}", qwen_ready.audio_url.unwrap()))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(
        qwen_msg_bytes.as_ref(),
        b"QWEN-OPUS:qwen3-tts-1.7b:uk_london_male"
    );
    assert_eq!(qwen_calls.lock().unwrap().len(), 3);
    assert_eq!(google_calls.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn composite_tts_catalog_falls_back_to_secondary_when_primary_unavailable() {

    let failing_qwen = Router::new().route(
        "/v1/audio/voices",
        get(|| async { StatusCode::INTERNAL_SERVER_ERROR }),
    );
    let qwen_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let qwen_addr = qwen_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(qwen_listener, failing_qwen).await.unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, None, TtsProviderKind::OpenaiCompat);
    let store = Store::open(&config.db_path(), &config.audio_dir()).unwrap();
    let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone()).unwrap();
    let stt = Arc::new(SttService::new(&config));
    let primary: Arc<dyn TtsProvider> = Arc::new(OpenAiCompatProvider::new(
        format!("http://{qwen_addr}"),
        None,
        "qwen3-tts-0.6b",
        None,
    ));
    let secondary: Arc<dyn TtsProvider> = Arc::new(GoogleChirpProvider::new(
        "http://127.0.0.1:1",
        GoogleTtsAuth::ApiKey("test-key".to_string()),
        None,
        "en-GB-Chirp3-HD-Charon",
        "en-US",
    ));
    let composite: Arc<dyn TtsProvider> = Arc::new(CompositeTtsProvider::new(primary, secondary));

    let state = AppState::with_components(config, store, Some(composite), stt, push)
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let req = Request::builder()
        .uri(format!("{API_PREFIX}/voices"))
        .body(Body::empty())
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let catalog: VoicesCatalogResponse = read_json(resp).await;
    assert_eq!(catalog.voices.len(), 120);
    assert!(
        catalog
            .voices
            .iter()
            .all(|v| v.id.contains("-Chirp3-HD-"))
    );
    assert!(catalog.models.is_empty());
    assert!(catalog.active_model.is_none());
}

#[tokio::test]
async fn google_chirp_voices_endpoint_discovers_and_caches_live_catalog() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let voices_hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&voices_hits);
    let mock_google = Router::new().route(
        "/v1/voices",
        get(move || {
            let hits = Arc::clone(&hits_clone);
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                Json(json!({
                    "voices": [
                        {
                            "languageCodes": ["en-GB"],
                            "name": "en-GB-Standard-A",
                            "ssmlGender": "FEMALE",
                            "naturalSampleRateHertz": 24000
                        },
                        {
                            "languageCodes": ["nl-NL"],
                            "name": "nl-NL-Chirp3-HD-Sulafat",
                            "ssmlGender": "FEMALE",
                            "naturalSampleRateHertz": 24000
                        },
                        {
                            "languageCodes": ["en-GB"],
                            "name": "en-GB-Chirp3-HD-Achernar",
                            "ssmlGender": "FEMALE",
                            "naturalSampleRateHertz": 24000
                        },
                        {
                            "languageCodes": ["en-US"],
                            "name": "en-US-Chirp3-HD-Charon",
                            "ssmlGender": "MALE",
                            "naturalSampleRateHertz": 24000
                        },
                        {
                            "languageCodes": ["fr-FR"],
                            "name": "fr-FR-Chirp3-HD-Puck",
                            "ssmlGender": "MALE",
                            "naturalSampleRateHertz": 24000
                        }
                    ]
                }))
            }
        }),
    );

    let google_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let google_addr = google_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(google_listener, mock_google).await.unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, None, TtsProviderKind::GoogleChirp);
    let store = Store::open(&config.db_path(), &config.audio_dir()).unwrap();
    let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone()).unwrap();
    let stt = Arc::new(SttService::new(&config));
    let google: Arc<dyn TtsProvider> = Arc::new(GoogleChirpProvider::new(
        format!("http://{google_addr}"),
        GoogleTtsAuth::ApiKey("test-key".to_string()),
        None,
        "en-GB-Chirp3-HD-Charon",
        "en-US",
    ));

    let state = AppState::with_components(config, store, Some(google), stt, push)
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    // First GET /voices discovers live Chirp 3: HD entries filtered to default locales
    let req1 = Request::builder()
        .uri(format!("{API_PREFIX}/voices"))
        .body(Body::empty())
        .unwrap();
    let resp1 = app.clone().oneshot(req1).await.unwrap();
    assert_eq!(resp1.status(), StatusCode::OK);
    let cat1: VoicesCatalogResponse = read_json(resp1).await;
    assert_eq!(voices_hits.load(Ordering::SeqCst), 1);
    let ids: Vec<&str> = cat1.voices.iter().map(|v| v.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "en-GB-Chirp3-HD-Achernar",
            "en-US-Chirp3-HD-Charon",
            "nl-NL-Chirp3-HD-Sulafat",
        ]
    );
    assert_eq!(cat1.voices[0].label, "Achernar (UK · Chirp 3 HD)");
    assert_eq!(cat1.voices[0].gender, "female");
    assert_eq!(cat1.voices[1].gender, "male");
    assert_eq!(cat1.voices[2].label, "Sulafat (NL · Chirp 3 HD)");

    // Second GET /voices hits in-memory cache without re-querying /v1/voices
    let req2 = Request::builder()
        .uri(format!("{API_PREFIX}/voices"))
        .body(Body::empty())
        .unwrap();
    let resp2 = app.oneshot(req2).await.unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);
    let cat2: VoicesCatalogResponse = read_json(resp2).await;
    assert_eq!(voices_hits.load(Ordering::SeqCst), 1);
    assert_eq!(cat2.voices.len(), 3);
}

#[tokio::test]
async fn google_chirp_ssml_and_pause_preset_isolation_end_to_end() {

    let google_calls: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let calls_clone = Arc::clone(&google_calls);
    let mock_google = Router::new().route(
        "/v1/text:synthesize",
        post(move |Json(body): Json<Value>| {
            let calls = Arc::clone(&calls_clone);
            async move {
                calls.lock().unwrap().push(body);
                let encoded = base64::engine::general_purpose::STANDARD.encode(b"CHIRP-SSML-OPUS");
                Json(json!({ "audioContent": encoded }))
            }
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let google_addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, mock_google).await.unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, None, TtsProviderKind::GoogleChirp);
    let store = Store::open(&config.db_path(), &config.audio_dir()).unwrap();
    let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone()).unwrap();
    let stt = Arc::new(SttService::new(&config));
    let google: Arc<dyn TtsProvider> = Arc::new(GoogleChirpProvider::new(
        format!("http://{google_addr}"),
        GoogleTtsAuth::ApiKey("test-key".to_string()),
        None,
        "en-GB-Chirp3-HD-Charon",
        "en-US",
    ));

    let state = AppState::with_components(config, store, Some(google), stt, push)
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    // 1. Auto-SSML preview with dev jargon + studio pause preset
    let req1 = Request::builder()
        .method("POST")
        .uri(format!("{API_PREFIX}/voices/preview"))
        .header(header::CONTENT_TYPE, "application/json")
        .header("sec-fetch-site", "same-origin")
        .body(Body::from(
            serde_json::to_vec(&VoicePreviewRequest {
                voice_id: "en-GB-Chirp3-HD-Charon".to_string(),
                text: Some("Note: SQLite v0.2.8 is live. Check KWin & ROCm...".to_string()),
                model_id: None,
                pause_preset: Some("studio".to_string()),
                speed: None,
            })
            .unwrap(),
        ))
        .unwrap();
    let resp1 = app.clone().oneshot(req1).await.unwrap();
    assert_eq!(resp1.status(), StatusCode::OK);
    let preview1: VoicePreviewResponse = read_json(resp1).await;
    assert!(!preview1.cached);

    // 2. Plain text preview under pause_preset="off" sends input.text cleanly
    let req2 = Request::builder()
        .method("POST")
        .uri(format!("{API_PREFIX}/voices/preview"))
        .header(header::CONTENT_TYPE, "application/json")
        .header("sec-fetch-site", "same-origin")
        .body(Body::from(
            serde_json::to_vec(&VoicePreviewRequest {
                voice_id: "en-GB-Chirp3-HD-Charon".to_string(),
                text: Some("First sentence. Second sentence.".to_string()),
                model_id: None,
                pause_preset: Some("off".to_string()),
                speed: None,
            })
            .unwrap(),
        ))
        .unwrap();
    let resp2 = app.clone().oneshot(req2).await.unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);
    let preview2: VoicePreviewResponse = read_json(resp2).await;
    assert!(!preview2.cached);

    // 3. Same plain text under pause_preset="studio" misses cache and sends input.ssml with <break>
    let req3 = Request::builder()
        .method("POST")
        .uri(format!("{API_PREFIX}/voices/preview"))
        .header(header::CONTENT_TYPE, "application/json")
        .header("sec-fetch-site", "same-origin")
        .body(Body::from(
            serde_json::to_vec(&VoicePreviewRequest {
                voice_id: "en-GB-Chirp3-HD-Charon".to_string(),
                text: Some("First sentence. Second sentence.".to_string()),
                model_id: None,
                pause_preset: Some("studio".to_string()),
                speed: None,
            })
            .unwrap(),
        ))
        .unwrap();
    let resp3 = app.clone().oneshot(req3).await.unwrap();
    assert_eq!(resp3.status(), StatusCode::OK);
    let preview3: VoicePreviewResponse = read_json(resp3).await;
    assert!(!preview3.cached);
    assert_ne!(preview3.audio_url, preview2.audio_url);

    let calls = google_calls.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert!(calls[0]["input"].get("text").is_none());
    assert_eq!(
        calls[0]["input"]["ssml"],
        "<speak>Note:<break time=\"260ms\"/> <sub alias=\"sequel lite\">SQLite</sub> v0.2.8 is live.<break time=\"420ms\"/> Check <sub alias=\"K win\">KWin</sub> &amp; <sub alias=\"rock em\">ROCm</sub>...</speak>"
    );
    assert_eq!(calls[1]["input"]["text"], "First sentence. Second sentence.");
    assert!(calls[1]["input"].get("ssml").is_none());
    assert!(calls[2]["input"].get("text").is_none());
    assert_eq!(
        calls[2]["input"]["ssml"],
        "<speak>First sentence.<break time=\"420ms\"/> Second sentence.</speak>"
    );
}

// ---------------------------------------------------------------------------
// 23. Per-Session Speaking Speed Overrides & Voice Preview Custom Speed
// ---------------------------------------------------------------------------

#[tokio::test]
async fn per_session_speed_override_config_precedence_and_composite_tts_forwarding() {

    let qwen_calls: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let google_calls: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));

    let qwen_calls_clone = Arc::clone(&qwen_calls);
    let mock_qwen = Router::new().route(
        "/v1/audio/speech",
        post(move |Json(body): Json<Value>| {
            let log = Arc::clone(&qwen_calls_clone);
            async move {
                log.lock().unwrap().push(body);
                (
                    [(header::CONTENT_TYPE, "audio/ogg;codecs=opus")],
                    b"QWEN-SPEED-OPUS".to_vec(),
                )
            }
        }),
    );
    let qwen_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let qwen_addr = qwen_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(qwen_listener, mock_qwen).await.unwrap();
    });

    let google_calls_clone = Arc::clone(&google_calls);
    let mock_google = Router::new().route(
        "/v1/text:synthesize",
        post(move |Json(body): Json<Value>| {
            let log = Arc::clone(&google_calls_clone);
            async move {
                log.lock().unwrap().push(body);
                let b64 = base64::engine::general_purpose::STANDARD.encode(b"CHIRP-SPEED-OPUS");
                Json(json!({ "audioContent": b64 }))
            }
        }),
    );
    let google_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let google_addr = google_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(google_listener, mock_google).await.unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let mut config = test_config(&tmp, None, TtsProviderKind::OpenaiCompat);
    config.lead_in_ms = 0;
    let store = Store::open(&config.db_path(), &config.audio_dir()).unwrap();
    let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone()).unwrap();
    let stt = Arc::new(SttService::new(&config));
    let primary: Arc<dyn TtsProvider> = Arc::new(OpenAiCompatProvider::new(
        format!("http://{qwen_addr}"),
        None,
        "qwen3-tts-0.6b",
        Some("uk_london_male".to_string()),
    ));
    let secondary: Arc<dyn TtsProvider> = Arc::new(GoogleChirpProvider::new(
        format!("http://{google_addr}"),
        GoogleTtsAuth::ApiKey("test-key".to_string()),
        None,
        "en-GB-Chirp3-HD-Charon",
        "en-US",
    ));
    let composite: Arc<dyn TtsProvider> = Arc::new(CompositeTtsProvider::new(primary, secondary));

    let state = AppState::with_components(config, store, Some(composite), stt, push)
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    // 1. Initial GET /voices has empty session_speeds
    let initial: VoicesCatalogResponse = client
        .get(format!("{base}/voices"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(initial.session_speeds.is_empty());

    // 2. Validation: empty peer, out-of-range (0.5 / 2.0), and non-finite return 400 Bad Request
    for bad_payload in [
        json!({ "session_speed": { "peer": "   ", "speed": 1.1 } }),
        json!({ "session_speed": { "peer": "agent-qwen", "speed": 0.5 } }),
        json!({ "session_speed": { "peer": "agent-qwen", "speed": 2.0 } }),
        json!({ "session_speed": { "peer": "agent-qwen", "speed": 1e39_f64 } }),
    ] {
        let resp = client
            .put(format!("{base}/voices/config"))
            .header("sec-fetch-site", "same-origin")
            .json(&bad_payload)
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "expected 400 for payload {bad_payload}"
        );
    }

    // 3. Set per-session speed overrides for both Qwen and Google Chirp sessions
    let updated_qwen: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            session_speed: Some(SessionSpeedUpdate {
                peer: "agent-qwen".to_string(),
                speed: Some(1.25),
            }),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated_qwen.session_speeds.get("agent-qwen").copied(), Some(1.25));

    let updated_chirp: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            session_speed: Some(SessionSpeedUpdate {
                peer: "agent-chirp".to_string(),
                speed: Some(1.35),
            }),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated_chirp.session_speeds.get("agent-qwen").copied(), Some(1.25));
    assert_eq!(updated_chirp.session_speeds.get("agent-chirp").copied(), Some(1.35));

    let fetched: VoicesCatalogResponse = client
        .get(format!("{base}/voices"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(fetched.session_speeds.get("agent-qwen").copied(), Some(1.25));
    assert_eq!(fetched.session_speeds.get("agent-chirp").copied(), Some(1.35));

    // 4. POST /messages: User session speed override beats agent CLI --speed on BOTH backends
    let phrase = "Session speed override check.";
    let mut qwen_req = sample_create_req(MessageMode::Notify, phrase);
    qwen_req.agent_peer = "agent-qwen".to_string();
    qwen_req.voice_id = Some("uk_london_male".to_string());
    qwen_req.speed = Some(0.85);
    let qwen_msg1: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&qwen_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let qwen_ready1 = wait_for_message_audio(&client, &base, &qwen_msg1.message.id).await;
    let qwen_url_125 = qwen_ready1.audio_url.expect("expected qwen audio_url at 1.25");
    {
        let calls = qwen_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let spd = calls[0]["speed"].as_f64().expect("expected qwen speed 1.25");
        assert!((spd - 1.25).abs() < 0.001, "expected 1.25, got {spd}");
    }

    let mut chirp_req = sample_create_req(MessageMode::Notify, phrase);
    chirp_req.agent_peer = "agent-chirp".to_string();
    chirp_req.voice_id = Some("en-GB-Chirp3-HD-Charon".to_string());
    chirp_req.speed = Some(0.90);
    let chirp_msg1: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&chirp_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let chirp_ready1 = wait_for_message_audio(&client, &base, &chirp_msg1.message.id).await;
    let chirp_url_135 = chirp_ready1.audio_url.expect("expected chirp audio_url at 1.35");
    {
        let calls = google_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let rate = calls[0]["audioConfig"]["speakingRate"]
            .as_f64()
            .expect("expected chirp speakingRate 1.35");
        assert!((rate - 1.35).abs() < 0.001, "expected 1.35, got {rate}");
    }

    // 5. Updating session speed produces fresh synthesis with isolated cache hashes
    //    Explicit 1.0 override on agent-qwen overrides agent --speed (0.85) back to default 1.0
    let _: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            session_speed: Some(SessionSpeedUpdate {
                peer: "agent-qwen".to_string(),
                speed: Some(1.0),
            }),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let qwen_msg2: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&qwen_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let qwen_ready2 = wait_for_message_audio(&client, &base, &qwen_msg2.message.id).await;
    let qwen_url_100 = qwen_ready2.audio_url.expect("expected qwen audio_url at 1.0");
    assert_ne!(qwen_url_100, qwen_url_125);
    {
        let calls = qwen_calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(
            calls[1].get("speed").is_none(),
            "expected speed omitted at 1.0 override, got {:?}",
            calls[1]
        );
    }

    let _: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            session_speed: Some(SessionSpeedUpdate {
                peer: "agent-chirp".to_string(),
                speed: Some(0.80),
            }),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let chirp_msg2: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&chirp_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let chirp_ready2 = wait_for_message_audio(&client, &base, &chirp_msg2.message.id).await;
    let chirp_url_080 = chirp_ready2.audio_url.expect("expected chirp audio_url at 0.80");
    assert_ne!(chirp_url_080, chirp_url_135);
    {
        let calls = google_calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        let rate = calls[1]["audioConfig"]["speakingRate"]
            .as_f64()
            .expect("expected chirp speakingRate 0.80");
        assert!((rate - 0.80).abs() < 0.001, "expected 0.80, got {rate}");
    }

    // 6. Clearing overrides reverts cleanly to agent CLI --speed (or default 1.0)
    for peer in ["agent-qwen", "agent-chirp"] {
        let _: VoicesCatalogResponse = client
            .put(format!("{base}/voices/config"))
            .header("sec-fetch-site", "same-origin")
            .json(&UpdateVoiceConfigRequest {
                session_speed: Some(SessionSpeedUpdate {
                    peer: peer.to_string(),
                    speed: None,
                }),
                ..Default::default()
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
    }
    let cleared: VoicesCatalogResponse = client
        .get(format!("{base}/voices"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(cleared.session_speeds.is_empty());

    let qwen_msg3: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&qwen_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let qwen_ready3 = wait_for_message_audio(&client, &base, &qwen_msg3.message.id).await;
    let qwen_url_085 = qwen_ready3.audio_url.expect("expected qwen audio_url at 0.85");
    assert_ne!(qwen_url_085, qwen_url_125);
    assert_ne!(qwen_url_085, qwen_url_100);
    {
        let calls = qwen_calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        let spd = calls[2]["speed"].as_f64().expect("expected agent --speed 0.85");
        assert!((spd - 0.85).abs() < 0.001, "expected 0.85, got {spd}");
    }

    chirp_req.speed = None;
    let chirp_msg3: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&chirp_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let chirp_ready3 = wait_for_message_audio(&client, &base, &chirp_msg3.message.id).await;
    let chirp_url_100 = chirp_ready3.audio_url.expect("expected chirp audio_url at 1.0");
    assert_ne!(chirp_url_100, chirp_url_135);
    assert_ne!(chirp_url_100, chirp_url_080);
    {
        let calls = google_calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert!(
            calls[2]["audioConfig"].get("speakingRate").is_none(),
            "expected default speakingRate omitted, got {:?}",
            calls[2]
        );
    }
}

#[tokio::test]
async fn voice_preview_honors_optional_speed_and_isolates_cache() {

    let qwen_calls: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let google_calls: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));

    let qwen_calls_clone = Arc::clone(&qwen_calls);
    let mock_qwen = Router::new().route(
        "/v1/audio/speech",
        post(move |Json(body): Json<Value>| {
            let log = Arc::clone(&qwen_calls_clone);
            async move {
                log.lock().unwrap().push(body);
                (
                    [(header::CONTENT_TYPE, "audio/ogg;codecs=opus")],
                    b"QWEN-PREVIEW-OPUS".to_vec(),
                )
            }
        }),
    );
    let qwen_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let qwen_addr = qwen_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(qwen_listener, mock_qwen).await.unwrap();
    });

    let google_calls_clone = Arc::clone(&google_calls);
    let mock_google = Router::new().route(
        "/v1/text:synthesize",
        post(move |Json(body): Json<Value>| {
            let log = Arc::clone(&google_calls_clone);
            async move {
                log.lock().unwrap().push(body);
                let b64 = base64::engine::general_purpose::STANDARD.encode(b"CHIRP-PREVIEW-OPUS");
                Json(json!({ "audioContent": b64 }))
            }
        }),
    );
    let google_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let google_addr = google_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(google_listener, mock_google).await.unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, None, TtsProviderKind::OpenaiCompat);
    let store = Store::open(&config.db_path(), &config.audio_dir()).unwrap();
    let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone()).unwrap();
    let stt = Arc::new(SttService::new(&config));
    let primary: Arc<dyn TtsProvider> = Arc::new(OpenAiCompatProvider::new(
        format!("http://{qwen_addr}"),
        None,
        "qwen3-tts-0.6b",
        Some("uk_london_male".to_string()),
    ));
    let secondary: Arc<dyn TtsProvider> = Arc::new(GoogleChirpProvider::new(
        format!("http://{google_addr}"),
        GoogleTtsAuth::ApiKey("test-key".to_string()),
        None,
        "en-GB-Chirp3-HD-Charon",
        "en-US",
    ));
    let composite: Arc<dyn TtsProvider> = Arc::new(CompositeTtsProvider::new(primary, secondary));

    let state = AppState::with_components(config, store, Some(composite), stt, push)
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");
    let phrase = "Custom preview speed check.";

    // Configure per-voice speed 0.90 for uk_london_male
    let cfg_resp = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            voice_speed: Some(VoiceSpeedUpdate {
                voice_id: "uk_london_male".to_string(),
                speed: 0.9,
            }),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(cfg_resp.status(), StatusCode::OK);

    // 1. Preview without speed uses configured per-voice speed (0.90)
    let p_default: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "uk_london_male".to_string(),
            text: Some(phrase.to_string()),
            model_id: None,
            pause_preset: None,
            speed: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!p_default.cached);

    // 2. Preview with explicit speed=1.30 overrides per-voice speed and gets distinct cache hash
    let p_fast: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "uk_london_male".to_string(),
            text: Some(phrase.to_string()),
            model_id: None,
            pause_preset: None,
            speed: Some(1.30),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!p_fast.cached);
    assert_ne!(p_fast.audio_url, p_default.audio_url);

    // Repeating same custom speed hits cache
    let p_fast_cached: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "uk_london_male".to_string(),
            text: Some(phrase.to_string()),
            model_id: None,
            pause_preset: None,
            speed: Some(1.30),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(p_fast_cached.cached);
    assert_eq!(p_fast_cached.audio_url, p_fast.audio_url);

    {
        let calls = qwen_calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!((calls[0]["speed"].as_f64().unwrap() - 0.90).abs() < 0.001);
        assert!((calls[1]["speed"].as_f64().unwrap() - 1.30).abs() < 0.001);
    }

    // 3. Google Chirp preview with custom speeds forwards speakingRate and isolates cache
    let p_chirp_fast: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "en-GB-Chirp3-HD-Charon".to_string(),
            text: Some(phrase.to_string()),
            model_id: None,
            pause_preset: None,
            speed: Some(1.20),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!p_chirp_fast.cached);

    let p_chirp_slow: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "en-GB-Chirp3-HD-Charon".to_string(),
            text: Some(phrase.to_string()),
            model_id: None,
            pause_preset: None,
            speed: Some(0.85),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!p_chirp_slow.cached);
    assert_ne!(p_chirp_slow.audio_url, p_chirp_fast.audio_url);

    {
        let calls = google_calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!((calls[0]["audioConfig"]["speakingRate"].as_f64().unwrap() - 1.20).abs() < 0.001);
        assert!((calls[1]["audioConfig"]["speakingRate"].as_f64().unwrap() - 0.85).abs() < 0.001);
    }

    // 4. Out-of-range and non-finite preview speeds return 400 Bad Request
    for bad_speed in [json!(0.5), json!(2.0), json!(1e39_f64)] {
        let resp = client
            .post(format!("{base}/voices/preview"))
            .header("sec-fetch-site", "same-origin")
            .json(&json!({
                "voice_id": "uk_london_male",
                "text": phrase,
                "speed": bad_speed
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "expected 400 for preview speed {bad_speed}"
        );
    }
}

#[tokio::test]
async fn bundled_static_voice_previews_serve_instantly_and_bypass_on_custom_params() {

    let qwen_calls: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let google_calls: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));

    let qwen_calls_clone = Arc::clone(&qwen_calls);
    let mock_qwen = Router::new().route(
        "/v1/audio/speech",
        post(move |Json(body): Json<Value>| {
            let log = Arc::clone(&qwen_calls_clone);
            async move {
                log.lock().unwrap().push(body);
                (
                    [(header::CONTENT_TYPE, "audio/ogg;codecs=opus")],
                    b"LIVE-QWEN-OPUS".to_vec(),
                )
            }
        }),
    );
    let qwen_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let qwen_addr = qwen_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(qwen_listener, mock_qwen).await.unwrap();
    });

    let google_calls_clone = Arc::clone(&google_calls);
    let mock_google = Router::new().route(
        "/v1/text:synthesize",
        post(move |Json(body): Json<Value>| {
            let log = Arc::clone(&google_calls_clone);
            async move {
                log.lock().unwrap().push(body);
                let b64 = base64::engine::general_purpose::STANDARD.encode(b"LIVE-CHIRP-OPUS");
                Json(json!({ "audioContent": b64 }))
            }
        }),
    );
    let google_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let google_addr = google_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(google_listener, mock_google).await.unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let previews_dir = tmp.path().join("voice-previews");
    std::fs::create_dir_all(previews_dir.join("chirp3-hd")).unwrap();
    std::fs::create_dir_all(previews_dir.join("qwen3-tts-12hz-0.6b-base")).unwrap();
    std::fs::create_dir_all(previews_dir.join("qwen3-tts-12hz-1.7b-base")).unwrap();

    // Minimal valid OggS header with 48000*12 granule position => 12,000 ms
    let mut chirp_bytes = b"OggS\x00\x02\x00\x00\x00\x00\x00\x00\x00\x00OpusHead\x01\x01\x00\x00".to_vec();
    chirp_bytes.extend_from_slice(b"OggS\x00\x04");
    chirp_bytes.extend_from_slice(&(48_000_u64 * 12).to_le_bytes());
    chirp_bytes.extend_from_slice(b"-CHIRP-BUNDLED-OPUS");

    let qwen_06b_bytes = b"BUNDLED-QWEN-0.6B-OPUS".to_vec();
    let qwen_17b_bytes = b"BUNDLED-QWEN-1.7B-OPUS".to_vec();

    std::fs::write(
        previews_dir
            .join("chirp3-hd")
            .join("en-GB-Chirp3-HD-Charon.opus"),
        &chirp_bytes,
    )
    .unwrap();
    std::fs::write(
        previews_dir
            .join("qwen3-tts-12hz-0.6b-base")
            .join("uk_london_male.opus"),
        &qwen_06b_bytes,
    )
    .unwrap();
    std::fs::write(
        previews_dir
            .join("qwen3-tts-12hz-1.7b-base")
            .join("uk_london_male.opus"),
        &qwen_17b_bytes,
    )
    .unwrap();

    // Outside file used to verify path traversal never escapes previews_dir
    std::fs::write(tmp.path().join("secret.opus"), b"TOP-SECRET").unwrap();

    let mut config = test_config(&tmp, None, TtsProviderKind::OpenaiCompat);
    config.voice_previews_dir = Some(previews_dir);
    let store = Store::open(&config.db_path(), &config.audio_dir()).unwrap();
    let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone()).unwrap();
    let stt = Arc::new(SttService::new(&config));
    // Active Qwen model is 1.7B-Base
    let primary: Arc<dyn TtsProvider> = Arc::new(OpenAiCompatProvider::new(
        format!("http://{qwen_addr}"),
        None,
        "qwen3-tts-12hz-1.7b-base",
        Some("uk_london_male".to_string()),
    ));
    let secondary: Arc<dyn TtsProvider> = Arc::new(GoogleChirpProvider::new(
        format!("http://{google_addr}"),
        GoogleTtsAuth::ApiKey("test-key".to_string()),
        None,
        "en-GB-Chirp3-HD-Charon",
        "en-US",
    ));
    let composite: Arc<dyn TtsProvider> = Arc::new(CompositeTtsProvider::new(primary, secondary));

    let state = AppState::with_components(config, store, Some(composite), stt, push)
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    // 1. Chirp bundled static preview hits immediately with zero Google calls
    let chirp_resp: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "en-GB-Chirp3-HD-Charon".to_string(),
            text: None,
            model_id: None,
            pause_preset: None,
            speed: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(chirp_resp.cached);
    assert_eq!(
        chirp_resp.audio_url,
        format!("{API_PREFIX}/previews/chirp3-hd/en-GB-Chirp3-HD-Charon.opus")
    );
    assert_eq!(chirp_resp.duration_ms, 12_000);
    let chirp_get = client
        .get(format!("http://{addr}{}", chirp_resp.audio_url))
        .send()
        .await
        .unwrap();
    assert_eq!(chirp_get.status(), StatusCode::OK);
    assert!(
        chirp_get
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("audio/ogg")
    );
    assert_eq!(
        chirp_get
            .headers()
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap(),
        "public, max-age=31536000, immutable"
    );
    assert_eq!(chirp_get.bytes().await.unwrap().as_ref(), chirp_bytes.as_slice());

    // 2. Active Qwen 1.7B-Base hits bundled clip with zero Qwen calls
    let qwen_17b_resp: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "uk_london_male".to_string(),
            text: None,
            model_id: None,
            pause_preset: None,
            speed: Some(1.0),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(qwen_17b_resp.cached);
    assert_eq!(
        qwen_17b_resp.audio_url,
        format!("{API_PREFIX}/previews/qwen3-tts-12hz-1.7b-base/uk_london_male.opus")
    );
    let got_17b = client
        .get(format!("http://{addr}{}", qwen_17b_resp.audio_url))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(got_17b.as_ref(), qwen_17b_bytes.as_slice());

    // 3. NON-active Qwen 0.6B-Base via explicit model_id ALSO hits bundled clip immediately (no 409, zero GPU swap!)
    let qwen_06b_resp: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "uk_london_male".to_string(),
            text: None,
            model_id: Some("qwen3-tts-12hz-0.6b-base".to_string()),
            pause_preset: Some("off".to_string()),
            speed: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(qwen_06b_resp.cached);
    assert_eq!(
        qwen_06b_resp.audio_url,
        format!("{API_PREFIX}/previews/qwen3-tts-12hz-0.6b-base/uk_london_male.opus")
    );
    let got_06b = client
        .get(format!("http://{addr}{}", qwen_06b_resp.audio_url))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(got_06b.as_ref(), qwen_06b_bytes.as_slice());

    assert_eq!(google_calls.lock().unwrap().len(), 0);
    assert_eq!(qwen_calls.lock().unwrap().len(), 0);

    // 4. Custom text bypasses bundled clip and synthesizes live
    let custom_text_resp: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "uk_london_male".to_string(),
            text: Some("Custom text must synthesize live.".to_string()),
            model_id: None,
            pause_preset: None,
            speed: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!custom_text_resp.cached);
    assert!(custom_text_resp.audio_url.starts_with(&format!("{API_PREFIX}/audio/")));
    assert_eq!(qwen_calls.lock().unwrap().len(), 1);

    // 5. Custom speed bypasses bundled clip and synthesizes live
    let custom_speed_resp: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "en-GB-Chirp3-HD-Charon".to_string(),
            text: None,
            model_id: None,
            pause_preset: None,
            speed: Some(1.25),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!custom_speed_resp.cached);
    assert!(custom_speed_resp.audio_url.starts_with(&format!("{API_PREFIX}/audio/")));
    assert_eq!(google_calls.lock().unwrap().len(), 1);

    // 6. Non-"off" pause preset bypasses bundled clip and synthesizes live
    let studio_pause_resp: VoicePreviewResponse = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "en-GB-Chirp3-HD-Charon".to_string(),
            text: None,
            model_id: None,
            pause_preset: Some("studio".to_string()),
            speed: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!studio_pause_resp.cached);
    assert_eq!(google_calls.lock().unwrap().len(), 2);

    // 7. Path traversal attempts are rejected cleanly
    for bad_path in [
        format!("{base}/previews/..%2F/secret.opus"),
        format!("{base}/previews/chirp3-hd/..%2F..%2Fsecret.opus"),
        format!("{base}/previews/..%2Fsecret/foo.opus"),
        format!("{base}/previews/chirp3-hd/en-GB-Chirp3-HD-Charon.wav"),
        format!("{base}/previews/.hidden/en-GB-Chirp3-HD-Charon.opus"),
    ] {
        let resp = client.get(&bad_path).send().await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "expected 400 Bad Request for traversal/invalid path {bad_path}"
        );
    }

    // Traversal in POST voice_id must never serve ../secret.opus from bundled dir
    let traversal_post = client
        .post(format!("{base}/voices/preview"))
        .header("sec-fetch-site", "same-origin")
        .json(&VoicePreviewRequest {
            voice_id: "../../secret".to_string(),
            text: None,
            model_id: Some("qwen3-tts-12hz-0.6b-base".to_string()),
            pause_preset: None,
            speed: None,
        })
        .send()
        .await
        .unwrap();
    // Non-active model without valid bundled clip falls through to 409 Conflict (never 200 with secret file!)
    assert_eq!(traversal_post.status(), StatusCode::CONFLICT);
}

// ---------------------------------------------------------------------------
// Remote Browser Open (`POST /api/v1/voice/open`)
// ---------------------------------------------------------------------------

async fn next_sse_named_event(resp: &mut reqwest::Response) -> (Option<String>, StreamEvent) {
    let mut buf = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    loop {
        if let Some(pos) = buf.find("\n\n") {
            let block = buf[..pos].to_string();
            buf.drain(..pos + 2);
            let mut event_name: Option<String> = None;
            let mut data_lines = Vec::new();
            for line in block.lines() {
                if let Some(rest) = line.strip_prefix("event:") {
                    event_name = Some(rest.trim().to_string());
                } else if let Some(rest) = line.strip_prefix("data:") {
                    data_lines.push(rest.trim_start());
                }
            }
            if !data_lines.is_empty() {
                let payload = data_lines.join("\n");
                if let Ok(evt) = serde_json::from_str::<StreamEvent>(&payload) {
                    return (event_name, evt);
                }
            }
            continue;
        }
        let chunk = tokio::time::timeout_at(deadline, resp.chunk())
            .await
            .expect("timed out waiting for SSE event")
            .unwrap()
            .expect("SSE stream ended unexpectedly");
        buf.push_str(&String::from_utf8_lossy(&chunk));
    }
}

#[tokio::test]
async fn remote_open_validates_schemes_routes_active_and_platform_and_emits_sse() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, Some("open-secret"), TtsProviderKind::None);
    let state = AppState::from_config(config)
        .unwrap()
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");
    let auth = "Bearer open-secret";

    // 1. Missing bearer token -> 401
    let unauth = client
        .post(format!("{base}/open"))
        .json(&OpenUrlRequest {
            url: "https://example.com".to_string(),
            device: None,
            label: None,
            from_peer: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 2. Unsafe schemes -> 400 Bad Request
    for unsafe_url in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "ms-msdt:/id",
        "intent://scan/#Intent;scheme=zxing;end",
        "data:text/html,<script>alert(1)</script>",
        "vbscript:msgbox(1)",
        "https://example.com/has space",
        "https://example.com/a\nb",
    ] {
        let resp = client
            .post(format!("{base}/open"))
            .header(header::AUTHORIZATION, auth)
            .json(&OpenUrlRequest {
                url: unsafe_url.to_string(),
                device: Some("windows-abc".to_string()),
                label: None,
                from_peer: None,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "expected 400 for unsafe URL {unsafe_url:?}"
        );
    }

    // 3. No devices connected -> 404 with clear message
    let no_dev = client
        .post(format!("{base}/open"))
        .header(header::AUTHORIZATION, auth)
        .json(&OpenUrlRequest {
            url: "https://example.com".to_string(),
            device: None,
            label: None,
            from_peer: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(no_dev.status(), StatusCode::NOT_FOUND);
    let no_dev_body: Value = no_dev.json().await.unwrap();
    assert!(
        no_dev_body["error"]
            .as_str()
            .unwrap_or("")
            .contains("no active VoxLoop device connected"),
        "unexpected error body: {no_dev_body}"
    );

    // 4. Connect SSE streams for linux, windows, and android devices
    let mut linux_sse = client
        .get(format!("{base}/stream?device_id=linux-desk1"))
        .send()
        .await
        .unwrap();
    assert_eq!(linux_sse.status(), StatusCode::OK);
    let _ = next_sse_named_event(&mut linux_sse).await; // QueueSnapshot

    let mut windows_sse = client
        .get(format!("{base}/stream?device_id=windows-laptop1"))
        .send()
        .await
        .unwrap();
    assert_eq!(windows_sse.status(), StatusCode::OK);
    let _ = next_sse_named_event(&mut windows_sse).await; // QueueSnapshot

    let mut android_sse = client
        .get(format!("{base}/stream?device_id=android-pixel1"))
        .send()
        .await
        .unwrap();
    assert_eq!(android_sse.status(), StatusCode::OK);
    let _ = next_sse_named_event(&mut android_sse).await; // QueueSnapshot

    // First connected device initialized last_active_device -> linux-desk1
    let open_default: OpenUrlResponse = client
        .post(format!("{base}/open"))
        .header(header::AUTHORIZATION, auth)
        .json(&OpenUrlRequest {
            url: "https://artifacts.example.com/artifacts/plan/".to_string(),
            device: None,
            label: Some("Plan".to_string()),
            from_peer: Some("agy-voxloop-1234".to_string()),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(open_default.ok);
    assert_eq!(open_default.target_device, "linux-desk1");
    assert!(open_default.delivered_sse);
    assert_eq!(open_default.push_sent, 0);

    // Verify named SSE event "open_url" with matching fields
    let (ev_name, ev_payload) = next_sse_named_event(&mut linux_sse).await;
    assert_eq!(ev_name.as_deref(), Some("open_url"));
    match ev_payload {
        StreamEvent::OpenUrl(open) => {
            assert_eq!(open.id, open_default.id);
            assert_eq!(open.target_device, "linux-desk1");
            assert_eq!(open.url, "https://artifacts.example.com/artifacts/plan/");
            assert_eq!(open.label.as_deref(), Some("Plan"));
            assert_eq!(open.from_peer.as_deref(), Some("agy-voxloop-1234"));
        }
        other => panic!("expected OpenUrl SSE event, got: {other:?}"),
    }

    // 5. Post a reply from windows-laptop1 -> default (`active`) now routes to windows-laptop1
    let msg_created: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .header(header::AUTHORIZATION, auth)
        .json(&sample_create_req(MessageMode::Ask, "Open it?"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let reply_resp = client
        .post(format!("{base}/messages/{}/reply", msg_created.message.id))
        .header("sec-fetch-site", "same-origin")
        .json(&ReplyRequest {
            text: "Yes, open it".to_string(),
            via: ReplyVia::Voice,
            device_id: Some("windows-laptop1".to_string()),
            attachment_ids: Vec::new(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(reply_resp.status(), StatusCode::OK);

    let open_after_reply: OpenUrlResponse = client
        .post(format!("{base}/open"))
        .header(header::AUTHORIZATION, auth)
        .json(&OpenUrlRequest {
            url: "https://example.com/after-reply".to_string(),
            device: Some("active".to_string()),
            label: None,
            from_peer: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(open_after_reply.target_device, "windows-laptop1");
    assert!(open_after_reply.delivered_sse);

    // 6. Post a dispatch from android-pixel1 -> default (`active`) routes to android-pixel1
    let dispatch_resp = client
        .post(format!("{base}/dispatch/send"))
        .header("sec-fetch-site", "same-origin")
        .json(&DispatchSendRequest {
            peer: "agy-demo-1".to_string(),
            source: SessionSource::Voxloop,
            text: "Open the dashboard".to_string(),
            device_id: Some("android-pixel1".to_string()),
            attachment_ids: Vec::new(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(dispatch_resp.status(), StatusCode::OK);

    let open_after_dispatch: OpenUrlResponse = client
        .post(format!("{base}/open"))
        .header(header::AUTHORIZATION, auth)
        .json(&OpenUrlRequest {
            url: "https://example.com/after-dispatch".to_string(),
            device: None,
            label: None,
            from_peer: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(open_after_dispatch.target_device, "android-pixel1");
    assert!(open_after_dispatch.delivered_sse);

    // 7. Claim active speaker on linux-desk1 -> default (`active`) switches to linux-desk1
    let speaker_resp = client
        .post(format!("{base}/devices/active-speaker"))
        .header("sec-fetch-site", "same-origin")
        .json(&ActiveSpeakerRequest {
            device_id: "linux-desk1".to_string(),
            label: Some("Linux desktop".to_string()),
            platform: Some("linux".to_string()),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(speaker_resp.status(), StatusCode::OK);

    let open_after_speaker: OpenUrlResponse = client
        .post(format!("{base}/open"))
        .header(header::AUTHORIZATION, auth)
        .json(&OpenUrlRequest {
            url: "https://example.com/after-speaker".to_string(),
            device: None,
            label: None,
            from_peer: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(open_after_speaker.target_device, "linux-desk1");
    assert!(open_after_speaker.delivered_sse);

    // 8. Platform selectors route to matching device prefix
    for (selector, expected_device) in [
        ("windows", "windows-laptop1"),
        ("linux", "linux-desk1"),
        ("android", "android-pixel1"),
    ] {
        let resp: OpenUrlResponse = client
            .post(format!("{base}/open"))
            .header(header::AUTHORIZATION, auth)
            .json(&OpenUrlRequest {
                url: format!("https://example.com/{selector}"),
                device: Some(selector.to_string()),
                label: None,
                from_peer: None,
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            resp.target_device, expected_device,
            "selector {selector} should route to {expected_device}"
        );
        assert!(resp.delivered_sse);
    }

    // 9. Exact offline device ID returns delivered_sse=false
    let offline_resp: OpenUrlResponse = client
        .post(format!("{base}/open"))
        .header(header::AUTHORIZATION, auth)
        .json(&OpenUrlRequest {
            url: "https://example.com/offline".to_string(),
            device: Some("macos-offline99".to_string()),
            label: None,
            from_peer: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(offline_resp.target_device, "macos-offline99");
    assert!(!offline_resp.delivered_sse);
}

struct BufferedSseReader {
    resp: reqwest::Response,
    buf: String,
}

impl BufferedSseReader {
    fn new(resp: reqwest::Response) -> Self {
        Self {
            resp,
            buf: String::new(),
        }
    }

    async fn try_next_named_event(
        &mut self,
        timeout: Duration,
    ) -> Option<(Option<String>, StreamEvent)> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if let Some(pos) = self.buf.find("\n\n") {
                let block = self.buf[..pos].to_string();
                self.buf.drain(..pos + 2);
                let mut event_name: Option<String> = None;
                let mut data_lines = Vec::new();
                for line in block.lines() {
                    if let Some(rest) = line.strip_prefix("event:") {
                        event_name = Some(rest.trim().to_string());
                    } else if let Some(rest) = line.strip_prefix("data:") {
                        data_lines.push(rest.trim_start());
                    }
                }
                if !data_lines.is_empty() {
                    let payload = data_lines.join("\n");
                    if let Ok(evt) = serde_json::from_str::<StreamEvent>(&payload) {
                        return Some((event_name, evt));
                    }
                }
                continue;
            }
            let chunk = match tokio::time::timeout_at(deadline, self.resp.chunk()).await {
                Ok(Ok(Some(chunk))) => chunk,
                Ok(Ok(None)) | Err(_) => return None,
                Ok(Err(err)) => panic!("SSE read error: {err}"),
            };
            self.buf.push_str(&String::from_utf8_lossy(&chunk));
        }
    }

    async fn next_named_event(&mut self) -> (Option<String>, StreamEvent) {
        self.try_next_named_event(Duration::from_secs(4))
            .await
            .expect("timed out waiting for SSE event")
    }
}

#[tokio::test]
async fn open_url_offline_queues_and_replays_once_on_sse_reconnect() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, Some("open-queue-secret"), TtsProviderKind::None);
    let state = AppState::from_config(config)
        .unwrap()
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");
    let auth = "Bearer open-queue-secret";
    let device_id = "linux-desk-reconnect";

    // 1. Queue URLs while target device is offline (delivered_sse == false), including a retry of the first URL.
    let first_resp: OpenUrlResponse = client
        .post(format!("{base}/open"))
        .header(header::AUTHORIZATION, auth)
        .json(&OpenUrlRequest {
            url: "https://example.com/first".to_string(),
            device: Some(device_id.to_string()),
            label: Some("First".to_string()),
            from_peer: Some("agent-1".to_string()),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(first_resp.ok);
    assert_eq!(first_resp.target_device, device_id);
    assert!(!first_resp.delivered_sse);

    let second_resp: OpenUrlResponse = client
        .post(format!("{base}/open"))
        .header(header::AUTHORIZATION, auth)
        .json(&OpenUrlRequest {
            url: "https://example.com/second".to_string(),
            device: Some(device_id.to_string()),
            label: Some("Second".to_string()),
            from_peer: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!second_resp.delivered_sse);

    let retry_resp: OpenUrlResponse = client
        .post(format!("{base}/open"))
        .header(header::AUTHORIZATION, auth)
        .json(&OpenUrlRequest {
            url: "https://example.com/first".to_string(),
            device: Some(device_id.to_string()),
            label: Some("First Retry".to_string()),
            from_peer: Some("agent-2".to_string()),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!retry_resp.delivered_sse);
    assert_ne!(retry_resp.id, first_resp.id);

    // 2. Connect SSE stream for that device: expect queue_snapshot followed immediately by queued open_url events.
    let sse1_resp = client
        .get(format!("{base}/stream?device_id={device_id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(sse1_resp.status(), StatusCode::OK);
    let mut sse1 = BufferedSseReader::new(sse1_resp);

    let (_, snap1) = sse1.next_named_event().await;
    assert!(
        matches!(snap1, StreamEvent::QueueSnapshot { .. }),
        "expected QueueSnapshot first, got: {snap1:?}"
    );

    let (ev1_name, ev1_payload) = sse1.next_named_event().await;
    assert_eq!(ev1_name.as_deref(), Some("open_url"));
    match ev1_payload {
        StreamEvent::OpenUrl(open) => {
            assert_eq!(open.id, second_resp.id);
            assert_eq!(open.url, "https://example.com/second");
            assert_eq!(open.label.as_deref(), Some("Second"));
            assert_eq!(open.target_device, device_id);
        }
        other => panic!("expected queued OpenUrl event 1, got: {other:?}"),
    }

    let (ev2_name, ev2_payload) = sse1.next_named_event().await;
    assert_eq!(ev2_name.as_deref(), Some("open_url"));
    match ev2_payload {
        StreamEvent::OpenUrl(open) => {
            assert_eq!(open.id, retry_resp.id);
            assert_eq!(open.url, "https://example.com/first");
            assert_eq!(open.label.as_deref(), Some("First Retry"));
            assert_eq!(open.from_peer.as_deref(), Some("agent-2"));
            assert_eq!(open.target_device, device_id);
        }
        other => panic!("expected queued OpenUrl event 2, got: {other:?}"),
    }

    assert!(
        sse1.try_next_named_event(Duration::from_millis(200))
            .await
            .is_none(),
        "did not expect extra replayed events on first connect"
    );

    // 3. Disconnect and reconnect: already-drained queued URLs must NOT replay again.
    drop(sse1);
    let sse2_resp = client
        .get(format!("{base}/stream?device_id={device_id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(sse2_resp.status(), StatusCode::OK);
    let mut sse2 = BufferedSseReader::new(sse2_resp);

    let (_, snap2) = sse2.next_named_event().await;
    assert!(matches!(snap2, StreamEvent::QueueSnapshot { .. }));
    assert!(
        sse2.try_next_named_event(Duration::from_millis(200))
            .await
            .is_none(),
        "second reconnect must not replay previously drained open_url events"
    );

    // 4. Send an online open_url while sse2 is connected (delivered_sse == true).
    let online_resp: OpenUrlResponse = client
        .post(format!("{base}/open"))
        .header(header::AUTHORIZATION, auth)
        .json(&OpenUrlRequest {
            url: "https://example.com/online-live".to_string(),
            device: Some(device_id.to_string()),
            label: Some("Live".to_string()),
            from_peer: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(online_resp.delivered_sse);

    let (live_name, live_payload) = sse2.next_named_event().await;
    assert_eq!(live_name.as_deref(), Some("open_url"));
    match live_payload {
        StreamEvent::OpenUrl(open) => {
            assert_eq!(open.id, online_resp.id);
            assert_eq!(open.url, "https://example.com/online-live");
        }
        other => panic!("expected live OpenUrl event, got: {other:?}"),
    }

    // 5. Reconnect again: online delivery must NOT be replayed.
    drop(sse2);
    let sse3_resp = client
        .get(format!("{base}/stream?device_id={device_id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(sse3_resp.status(), StatusCode::OK);
    let mut sse3 = BufferedSseReader::new(sse3_resp);

    let (_, snap3) = sse3.next_named_event().await;
    assert!(matches!(snap3, StreamEvent::QueueSnapshot { .. }));
    assert!(
        sse3.try_next_named_event(Duration::from_millis(200))
            .await
            .is_none(),
        "online delivery must not be replayed on later reconnect"
    );
}

// ---------------------------------------------------------------------------
// Speaker Verification ("Only My Voice") CRUD + Real CAM++ ONNX End-to-End
// ---------------------------------------------------------------------------

fn encode_pcm16k_wav(pcm: &[f32]) -> Vec<u8> {
    let data_len = (pcm.len() * 2) as u32;
    let riff_len = 36 + data_len;
    let mut out = Vec::with_capacity((44 + data_len) as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_len.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&16_000u32.to_le_bytes());
    out.extend_from_slice(&32_000u32.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for &sample in pcm {
        let clamped = sample.clamp(-1.0, 1.0);
        let s16 = (clamped * i16::MAX as f32).round() as i16;
        out.extend_from_slice(&s16.to_le_bytes());
    }
    out
}

#[tokio::test]
async fn speaker_profile_crud_lifecycle_and_validation() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, None, TtsProviderKind::None);
    let state = AppState::from_config(config).unwrap();
    let app = build_router(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app.clone()).await.unwrap();
    });

    let base = format!("http://{addr}{API_PREFIX}");
    let client = reqwest::Client::new();

    // 1. Default status before enrollment
    let initial: SpeakerProfileStatus = client
        .get(format!("{base}/speaker"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!initial.model_ready);
    assert!(!initial.enrolled);
    assert_eq!(initial.sample_count, 0);
    assert!(!initial.enabled);
    assert!((initial.threshold - 0.52).abs() < 1e-6);
    assert!(!initial.apply_to_ptt);
    assert!(initial.updated_at.is_none());

    // 2. PUT /speaker/settings clamps high/low thresholds and persists flags
    let updated: SpeakerProfileStatus = client
        .put(format!("{base}/speaker/settings"))
        .json(&UpdateSpeakerSettingsRequest {
            enabled: Some(true),
            threshold: Some(0.99),
            apply_to_ptt: Some(true),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(updated.enabled);
    assert!((updated.threshold - 0.85).abs() < 1e-6);
    assert!(updated.apply_to_ptt);
    assert!(updated.updated_at.is_some());

    let low_clamped: SpeakerProfileStatus = client
        .put(format!("{base}/speaker/settings"))
        .json(&UpdateSpeakerSettingsRequest {
            enabled: None,
            threshold: Some(0.05),
            apply_to_ptt: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!((low_clamped.threshold - 0.25).abs() < 1e-6);
    assert!(low_clamped.enabled);
    assert!(low_clamped.apply_to_ptt);

    // 3. Cross-site mutation blocked with 403
    let csrf_resp = client
        .put(format!("{base}/speaker/settings"))
        .header("sec-fetch-site", "cross-site")
        .json(&UpdateSpeakerSettingsRequest {
            enabled: Some(false),
            threshold: None,
            apply_to_ptt: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(csrf_resp.status(), StatusCode::FORBIDDEN);

    // 4. POST /speaker/verify when unenrolled returns enrolled=false cleanly
    let silent_wav = make_silent_wav_16k(8_000);
    let verify_form = reqwest::multipart::Form::new().part(
        "audio",
        reqwest::multipart::Part::bytes(silent_wav.clone())
            .file_name("clip.wav")
            .mime_str("audio/wav")
            .unwrap(),
    );
    let verify_resp = client
        .post(format!("{base}/speaker/verify"))
        .multipart(verify_form)
        .send()
        .await
        .unwrap();
    assert_eq!(verify_resp.status(), StatusCode::OK);
    let verify_body: SpeakerVerifyResponse = verify_resp.json().await.unwrap();
    assert!(!verify_body.enrolled);
    assert!(!verify_body.verified);
    assert_eq!(verify_body.score, 0.0);

    // 5. POST /speaker/enroll rejects too-short (<400ms) and silent clips
    let short_tone: Vec<f32> = (0..3_200)
        .map(|i| (2.0 * std::f32::consts::PI * 300.0 * i as f32 / 16_000.0).sin() * 0.4)
        .collect();
    let short_form = reqwest::multipart::Form::new().part(
        "audio",
        reqwest::multipart::Part::bytes(encode_pcm16k_wav(&short_tone))
            .file_name("short.wav")
            .mime_str("audio/wav")
            .unwrap(),
    );
    let short_resp = client
        .post(format!("{base}/speaker/enroll"))
        .multipart(short_form)
        .send()
        .await
        .unwrap();
    assert_eq!(short_resp.status(), StatusCode::BAD_REQUEST);

    let silent_form = reqwest::multipart::Form::new().part(
        "audio",
        reqwest::multipart::Part::bytes(silent_wav)
            .file_name("silent.wav")
            .mime_str("audio/wav")
            .unwrap(),
    );
    let silent_resp = client
        .post(format!("{base}/speaker/enroll"))
        .multipart(silent_form)
        .send()
        .await
        .unwrap();
    assert_eq!(silent_resp.status(), StatusCode::BAD_REQUEST);

    // 6. Store rolling 20-sample cap + DELETE /speaker clears samples/centroid and disables
    for i in 0..22 {
        let mut emb = vec![0.0f32; 8];
        emb[i % 8] = 1.0;
        state.store.add_speaker_sample(emb).unwrap();
    }
    let after_samples: SpeakerProfileStatus = client
        .get(format!("{base}/speaker"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(after_samples.enrolled);
    assert_eq!(after_samples.sample_count, 20);
    assert!(after_samples.enabled);

    let cleared: SpeakerProfileStatus = client
        .delete(format!("{base}/speaker"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!cleared.enrolled);
    assert_eq!(cleared.sample_count, 0);
    assert!(!cleared.enabled);
}

#[tokio::test]
async fn speaker_verification_real_onnx_end_to_end() {
    let data_root = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".local/share/voxloop");
    let model_src = data_root.join("models/speaker/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx");
    let speaker_a_wav = data_root.join("qwen3-tts/voices/studio_au_male.wav");
    let speaker_b_wav = data_root.join("qwen3-tts/voices/studio_uk_female.wav");

    if !model_src.is_file() || !speaker_a_wav.is_file() || !speaker_b_wav.is_file() {
        eprintln!(
            "skipping real ONNX speaker verification test: model or sample WAVs not present on disk"
        );
        return;
    }

    let tmp = TempDir::new().unwrap();
    let speaker_dir = tmp.path().join("models").join("speaker");
    std::fs::create_dir_all(&speaker_dir).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        &model_src,
        speaker_dir.join("3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx"),
    )
    .unwrap();
    #[cfg(not(unix))]
    std::fs::copy(
        &model_src,
        speaker_dir.join("3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx"),
    )
    .unwrap();

    let config = test_config(&tmp, None, TtsProviderKind::None);
    let state = AppState::from_config(config).unwrap();
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let base = format!("http://{addr}{API_PREFIX}");
    let client = reqwest::Client::new();

    let status: SpeakerProfileStatus = client
        .get(format!("{base}/speaker"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(status.model_ready);
    assert!(!status.enrolled);

    // Split speaker A into two non-overlapping halves so verification is strictly out-of-sample
    let a_bytes = std::fs::read(&speaker_a_wav).unwrap();
    let a_pcm = decode_audio_to_pcm16k(&a_bytes).await.unwrap();
    let mid = a_pcm.len() / 2;
    let a_enroll_wav = encode_pcm16k_wav(&a_pcm[..mid]);
    let a_verify_wav = encode_pcm16k_wav(&a_pcm[mid..]);
    let b_bytes = std::fs::read(&speaker_b_wav).unwrap();

    // 1. Enroll speaker A (first half)
    let enroll_form = reqwest::multipart::Form::new().part(
        "audio",
        reqwest::multipart::Part::bytes(a_enroll_wav)
            .file_name("enroll.wav")
            .mime_str("audio/wav")
            .unwrap(),
    );
    let enroll_resp = client
        .post(format!("{base}/speaker/enroll"))
        .multipart(enroll_form)
        .send()
        .await
        .unwrap();
    assert_eq!(enroll_resp.status(), StatusCode::OK);
    let enrolled: SpeakerEnrollResponse = enroll_resp.json().await.unwrap();
    assert!(enrolled.status.enrolled);
    assert!(enrolled.status.enabled);
    assert_eq!(enrolled.status.sample_count, 1);
    assert!(enrolled.sample_duration_ms >= 2_500);

    // 2. Verify same speaker (second half of speaker A) -> score > 0.65, verified = true
    let same_form = reqwest::multipart::Form::new().part(
        "audio",
        reqwest::multipart::Part::bytes(a_verify_wav)
            .file_name("same.wav")
            .mime_str("audio/wav")
            .unwrap(),
    );
    let same_resp: SpeakerVerifyResponse = client
        .post(format!("{base}/speaker/verify"))
        .multipart(same_form)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(same_resp.enrolled);
    assert!(
        same_resp.verified && same_resp.score > 0.65,
        "expected same-speaker score > 0.65, got {same_resp:?}"
    );

    // 2b. Verify same speaker with 400 ms pre-roll + 3.0 s trailing silence/hiss
    // (simulating hands-free capture timeout) STILL scores > 0.65 after silence stripping
    let mut prng: u64 = 0x517c_c1b7_2722_0a95;
    let mut next_hiss = |amp: f32| -> f32 {
        prng = prng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let u = ((prng >> 33) as f32) / (u32::MAX as f32 / 2.0) - 1.0;
        u * amp
    };
    let mut a_verify_padded = Vec::with_capacity(6_400 + (a_pcm.len() - mid) + 48_000);
    for _ in 0..6_400 {
        a_verify_padded.push(next_hiss(0.006));
    }
    a_verify_padded.extend_from_slice(&a_pcm[mid..]);
    for _ in 0..48_000 {
        a_verify_padded.push(next_hiss(0.006));
    }
    let padded_form = reqwest::multipart::Form::new().part(
        "audio",
        reqwest::multipart::Part::bytes(encode_pcm16k_wav(&a_verify_padded))
            .file_name("same_trailing_silence.wav")
            .mime_str("audio/wav")
            .unwrap(),
    );
    let padded_resp: SpeakerVerifyResponse = client
        .post(format!("{base}/speaker/verify"))
        .multipart(padded_form)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(padded_resp.enrolled);
    eprintln!(
        "real ONNX speaker scores: clean_same={:.4}, padded_3s_silence_same={:.4}",
        same_resp.score, padded_resp.score
    );
    assert!(
        padded_resp.verified && padded_resp.score > 0.65,
        "expected same-speaker with 3s trailing silence score > 0.65, got {padded_resp:?}"
    );

    // 2c. Enroll a second distinct sample of speaker A (simulating a second device/mic
    // with lower gain + slight background noise) so multi-sample hybrid matching is exercised
    let a_second_mic: Vec<f32> = a_pcm[..mid]
        .iter()
        .map(|&s| (s * 0.55 + next_hiss(0.005)).clamp(-1.0, 1.0))
        .collect();
    let enroll2_form = reqwest::multipart::Form::new().part(
        "audio",
        reqwest::multipart::Part::bytes(encode_pcm16k_wav(&a_second_mic))
            .file_name("enroll_mic2.wav")
            .mime_str("audio/wav")
            .unwrap(),
    );
    let enroll2_resp = client
        .post(format!("{base}/speaker/enroll"))
        .multipart(enroll2_form)
        .send()
        .await
        .unwrap();
    assert_eq!(enroll2_resp.status(), StatusCode::OK);
    let enrolled2: SpeakerEnrollResponse = enroll2_resp.json().await.unwrap();
    assert_eq!(enrolled2.status.sample_count, 2);

    // 3. Verify different speaker (speaker B) against multi-sample profile -> score < 0.40, verified = false
    let diff_form = reqwest::multipart::Form::new().part(
        "audio",
        reqwest::multipart::Part::bytes(b_bytes.clone())
            .file_name("diff.wav")
            .mime_str("audio/wav")
            .unwrap(),
    );
    let diff_resp: SpeakerVerifyResponse = client
        .post(format!("{base}/speaker/verify"))
        .multipart(diff_form)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(diff_resp.enrolled);
    eprintln!(
        "real ONNX impostor score (2-sample profile): diff={:.4}",
        diff_resp.score
    );
    assert!(
        !diff_resp.verified && diff_resp.score < 0.40,
        "expected different-speaker score < 0.40, got {diff_resp:?}"
    );

    // 4. POST /transcribe?verify_speaker=true rejects different speaker and SKIPS STT
    // (Parakeet models are intentionally absent from `tmp`, so hitting STT would return 503)
    let rej_form = reqwest::multipart::Form::new().part(
        "audio",
        reqwest::multipart::Part::bytes(b_bytes.clone())
            .file_name("imposter.wav")
            .mime_str("audio/wav")
            .unwrap(),
    );
    let rej_resp = client
        .post(format!("{base}/transcribe?verify_speaker=true"))
        .multipart(rej_form)
        .send()
        .await
        .unwrap();
    assert_eq!(rej_resp.status(), StatusCode::OK);
    let tr: TranscribeResponse = rej_resp.json().await.unwrap();
    assert_eq!(tr.text, "");
    assert_eq!(tr.speaker_verified, Some(false));
    assert_eq!(tr.speaker_rejected, Some(true));
    assert!(
        tr.speaker_score.is_some_and(|s| s < 0.40),
        "expected speaker_score < 0.40, got {tr:?}"
    );

    // 4b. When apply_to_ptt is false, POST /transcribe?verify_speaker=true&is_ptt=true skips
    // speaker verification cleanly and reaches STT (503 since Parakeet models are absent).
    let ptt_skip_form = reqwest::multipart::Form::new().part(
        "audio",
        reqwest::multipart::Part::bytes(b_bytes.clone())
            .file_name("ptt_skip.wav")
            .mime_str("audio/wav")
            .unwrap(),
    );
    let ptt_skip_resp = client
        .post(format!("{base}/transcribe?verify_speaker=true&is_ptt=true"))
        .multipart(ptt_skip_form)
        .send()
        .await
        .unwrap();
    assert_eq!(ptt_skip_resp.status(), StatusCode::SERVICE_UNAVAILABLE);

    // 5. Enabling apply_to_ptt enforces verification on default /transcribe (no query param)
    // and on ?verify_speaker=true&is_ptt=true, while ?verify_speaker=false bypasses to STT (503).
    client
        .put(format!("{base}/speaker/settings"))
        .json(&UpdateSpeakerSettingsRequest {
            enabled: Some(true),
            threshold: None,
            apply_to_ptt: Some(true),
        })
        .send()
        .await
        .unwrap();

    let ptt_form = reqwest::multipart::Form::new().part(
        "audio",
        reqwest::multipart::Part::bytes(b_bytes.clone())
            .file_name("ptt_imposter.wav")
            .mime_str("audio/wav")
            .unwrap(),
    );
    let ptt_resp: TranscribeResponse = client
        .post(format!("{base}/transcribe"))
        .multipart(ptt_form)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ptt_resp.speaker_rejected, Some(true));
    assert_eq!(ptt_resp.text, "");

    let ptt_explicit_form = reqwest::multipart::Form::new().part(
        "audio",
        reqwest::multipart::Part::bytes(b_bytes.clone())
            .file_name("ptt_explicit_imposter.wav")
            .mime_str("audio/wav")
            .unwrap(),
    );
    let ptt_explicit_resp: TranscribeResponse = client
        .post(format!("{base}/transcribe?verify_speaker=true&is_ptt=true"))
        .multipart(ptt_explicit_form)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ptt_explicit_resp.speaker_rejected, Some(true));
    assert_eq!(ptt_explicit_resp.text, "");

    let bypass_form = reqwest::multipart::Form::new().part(
        "audio",
        reqwest::multipart::Part::bytes(b_bytes)
            .file_name("bypass.wav")
            .mime_str("audio/wav")
            .unwrap(),
    );
    let bypass_resp = client
        .post(format!("{base}/transcribe?verify_speaker=false"))
        .multipart(bypass_form)
        .send()
        .await
        .unwrap();
    assert_eq!(bypass_resp.status(), StatusCode::SERVICE_UNAVAILABLE);

    // 6. DELETE /speaker resets enrollment
    let del_status: SpeakerProfileStatus = client
        .delete(format!("{base}/speaker"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!del_status.enrolled);
    assert_eq!(del_status.sample_count, 0);
    assert!(!del_status.enabled);
}

fn make_tone_wav_16k(num_samples: u32) -> Vec<u8> {
    let data_len = num_samples * 2;
    let riff_len = 36 + data_len;
    let mut out = Vec::with_capacity((44 + data_len) as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_len.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&16_000u32.to_le_bytes());
    out.extend_from_slice(&32_000u32.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for i in 0..num_samples {
        let phase = 2.0 * std::f32::consts::PI * 440.0 * (i as f32) / 16_000.0;
        let sample = (phase.sin() * 8_000.0) as i16;
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

#[tokio::test]
async fn custom_stt_dictionary_persists_guards_csrf_and_rewrites_transcribe_preserving_raw_text() {

    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, None, TtsProviderKind::None);
    let store = Store::open(&config.db_path(), &config.audio_dir()).unwrap();
    let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone()).unwrap();
    let raw_transcript = "Um, check anti-gravity and main claw on tail scale, please.";
    let stt = Arc::new(SttService::local_only(
        voxloop_server::stt::parakeet::ParakeetOrtEngine::with_mock_transcript(raw_transcript),
    ));
    let state = AppState::with_components(config, store, None, stt, push)
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let base = format!("http://{addr}{API_PREFIX}");
    let client = reqwest::Client::new();

    // 1. GET /dictionary returns defaults and populated built-in dev terms
    let initial: DictionaryResponse = client
        .get(format!("{base}/dictionary"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(initial.config.enabled);
    assert!(initial.config.use_builtin_dev_terms);
    assert!(initial.config.entries.is_empty());
    assert!(
        initial
            .builtin_entries
            .iter()
            .any(|e| e.from == "anti-gravity" && e.to == "Antigravity")
    );
    assert!(
        !initial
            .builtin_entries
            .iter()
            .any(|e| e.from.eq_ignore_ascii_case("onyx"))
    );

    // 2. PUT /dictionary blocks cross-site requests via Sec-Fetch-Site guard
    let csrf_resp = client
        .put(format!("{base}/dictionary"))
        .header("Sec-Fetch-Site", "cross-site")
        .json(&UpdateDictionaryRequest {
            enabled: Some(false),
            use_builtin_dev_terms: None,
            entries: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(csrf_resp.status(), StatusCode::FORBIDDEN);

    // 3. PUT /dictionary rejects empty `from` / `to`
    let bad_resp = client
        .put(format!("{base}/dictionary"))
        .json(&UpdateDictionaryRequest {
            enabled: None,
            use_builtin_dev_terms: None,
            entries: Some(vec![DictionaryEntry {
                from: "   ".to_string(),
                to: "Main Claude".to_string(),
                enabled: true,
            }]),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

    // 4. PUT /dictionary saves custom rules and persists across GET
    let saved: DictionaryResponse = client
        .put(format!("{base}/dictionary"))
        .header("Sec-Fetch-Site", "same-origin")
        .json(&UpdateDictionaryRequest {
            enabled: Some(true),
            use_builtin_dev_terms: Some(true),
            entries: Some(vec![
                DictionaryEntry {
                    from: "  main claw  ".to_string(),
                    to: " Main Claude ".to_string(),
                    enabled: true,
                },
                DictionaryEntry {
                    from: "please".to_string(),
                    to: "SHOULD_NOT_APPLY".to_string(),
                    enabled: false,
                },
            ]),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(saved.config.entries.len(), 2);
    assert_eq!(saved.config.entries[0].from, "main claw");
    assert_eq!(saved.config.entries[0].to, "Main Claude");
    assert!(saved.config.entries[0].enabled);
    assert!(!saved.config.entries[1].enabled);

    let persisted: DictionaryResponse = client
        .get(format!("{base}/dictionary"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(persisted.config, saved.config);

    // 5. POST /transcribe?strip_fillers=true applies filler stripping + custom + built-in dictionary,
    //    while preserving untouched `raw_text`.
    let wav_bytes = make_tone_wav_16k(8_000);
    let form = reqwest::multipart::Form::new().part(
        "audio",
        reqwest::multipart::Part::bytes(wav_bytes.clone())
            .file_name("clip.wav")
            .mime_str("audio/wav")
            .unwrap(),
    );
    let tr_resp = client
        .post(format!("{base}/transcribe?strip_fillers=true"))
        .multipart(form)
        .send()
        .await
        .unwrap();
    assert_eq!(tr_resp.status(), StatusCode::OK);
    let tr: TranscribeResponse = tr_resp.json().await.unwrap();
    assert_eq!(
        tr.text,
        "Check Antigravity and Main Claude on Tailscale, please."
    );
    assert_eq!(tr.raw_text.as_deref(), Some(raw_transcript));

    // 6. Disabling the dictionary skips replacements while keeping raw_text intact.
    let disabled: DictionaryResponse = client
        .put(format!("{base}/dictionary"))
        .json(&UpdateDictionaryRequest {
            enabled: Some(false),
            use_builtin_dev_terms: None,
            entries: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!disabled.config.enabled);

    let form2 = reqwest::multipart::Form::new().part(
        "audio",
        reqwest::multipart::Part::bytes(wav_bytes)
            .file_name("clip.wav")
            .mime_str("audio/wav")
            .unwrap(),
    );
    let tr_off: TranscribeResponse = client
        .post(format!("{base}/transcribe?strip_fillers=true"))
        .multipart(form2)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        tr_off.text,
        "Check anti-gravity and main claw on tail scale, please."
    );
    assert_eq!(tr_off.raw_text.as_deref(), Some(raw_transcript));
}

#[tokio::test]
async fn preferred_voice_provider_policy_filters_catalog_and_routes_messages() {

    let qwen_calls: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let google_calls: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));

    // 1. Mock local OpenAI-compat backend (2 local voices)
    let qwen_calls_clone = Arc::clone(&qwen_calls);
    let mock_qwen = Router::new()
        .route(
            "/v1/audio/voices",
            get(|| async {
                Json(json!({
                    "active_model": "qwen3-tts-0.6b",
                    "voices": [
                        {
                            "id": "uk_london_male",
                            "label": "London Male",
                            "description": "Local British male voice",
                            "accent": "British",
                            "gender": "Male"
                        },
                        {
                            "id": "nova_warm",
                            "label": "Nova Warm",
                            "description": "Local American female voice",
                            "accent": "American",
                            "gender": "Female"
                        }
                    ]
                }))
            }),
        )
        .route(
            "/v1/audio/speech",
            post(move |Json(body): Json<Value>| {
                let log = Arc::clone(&qwen_calls_clone);
                async move {
                    let voice = body["voice"].as_str().unwrap_or("unknown").to_string();
                    log.lock().unwrap().push(body);
                    (
                        [(header::CONTENT_TYPE, "audio/ogg;codecs=opus")],
                        format!("LOCAL-OPUS:{voice}").into_bytes(),
                    )
                }
            }),
        );

    let qwen_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let qwen_addr = qwen_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(qwen_listener, mock_qwen).await.unwrap();
    });

    // 2. Mock Google Cloud Chirp 3: HD backend (3 English + 1 Dutch voice)
    let google_calls_clone = Arc::clone(&google_calls);
    let mock_google = Router::new()
        .route(
            "/v1/voices",
            get(|| async {
                Json(json!({
                    "voices": [
                        {
                            "languageCodes": ["en-GB"],
                            "name": "en-GB-Chirp3-HD-Charon",
                            "ssmlGender": "MALE"
                        },
                        {
                            "languageCodes": ["en-US"],
                            "name": "en-US-Chirp3-HD-Puck",
                            "ssmlGender": "MALE"
                        },
                        {
                            "languageCodes": ["en-AU"],
                            "name": "en-AU-Chirp3-HD-Aoede",
                            "ssmlGender": "FEMALE"
                        },
                        {
                            "languageCodes": ["nl-NL"],
                            "name": "nl-NL-Chirp3-HD-Sulafat",
                            "ssmlGender": "FEMALE"
                        }
                    ]
                }))
            }),
        )
        .route(
            "/v1/text:synthesize",
            post(move |Json(body): Json<Value>| {
                let log = Arc::clone(&google_calls_clone);
                async move {
                    let voice = body["voice"]["name"]
                        .as_str()
                        .unwrap_or("unknown")
                        .to_string();
                    log.lock().unwrap().push(body);
                    let payload = format!("CHIRP-OPUS:{voice}");
                    let b64 = base64::engine::general_purpose::STANDARD.encode(payload.as_bytes());
                    Json(json!({ "audioContent": b64 }))
                }
            }),
        );

    let google_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let google_addr = google_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(google_listener, mock_google).await.unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let mut config = test_config(&tmp, None, TtsProviderKind::OpenaiCompat);
    config.lead_in_ms = 0;
    config.intro_voice = None;
    let store = Store::open(&config.db_path(), &config.audio_dir()).unwrap();
    let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone()).unwrap();
    let stt = Arc::new(SttService::new(&config));
    let primary: Arc<dyn TtsProvider> = Arc::new(OpenAiCompatProvider::new(
        format!("http://{qwen_addr}"),
        None,
        "qwen3-tts-0.6b",
        Some("uk_london_male".to_string()),
    ));
    let secondary: Arc<dyn TtsProvider> = Arc::new(GoogleChirpProvider::new(
        format!("http://{google_addr}"),
        GoogleTtsAuth::ApiKey("test-google-key".to_string()),
        None,
        "en-GB-Chirp3-HD-Charon",
        "en-US",
    ));
    let composite: Arc<dyn TtsProvider> = Arc::new(CompositeTtsProvider::new(primary, secondary));

    let state = AppState::with_components(config, store, Some(composite), stt, push)
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    // 1. Default policy is "all"; both unfiltered and agent_filtered return all 6 voices
    let initial: VoicesCatalogResponse = client
        .get(format!("{base}/voices"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(initial.preferred_voice_provider, "all");
    assert_eq!(initial.voices.len(), 6);

    let initial_filtered: VoicesCatalogResponse = client
        .get(format!("{base}/voices?agent_filtered=true"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(initial_filtered.preferred_voice_provider, "all");
    assert_eq!(initial_filtered.voices.len(), 6);

    // 2. PUT /voices/config rejects invalid preferred_voice_provider with 400 Bad Request
    for invalid in ["", "   ", "elevenlabs", "cloud", "auto"] {
        let resp = client
            .put(format!("{base}/voices/config"))
            .header("sec-fetch-site", "same-origin")
            .json(&UpdateVoiceConfigRequest {
                preferred_voice_provider: Some(invalid.to_string()),
                ..Default::default()
            })
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "expected 400 for invalid preferred_voice_provider={invalid:?}"
        );
    }

    // 3. Set preferred_voice_provider = "google" (shorthand) -> normalizes & persists as "google_chirp"
    let set_google: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            preferred_voice_provider: Some("  Google ".to_string()),
            intro_voice: Some("nova_warm".to_string()),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(set_google.preferred_voice_provider, "google_chirp");
    assert_eq!(set_google.intro_voice.as_deref(), Some("nova_warm"));
    // Unfiltered UI catalog still includes all 6 voices
    assert_eq!(set_google.voices.len(), 6);

    // GET /voices?agent_filtered=true returns ONLY Google Chirp voices (excludes local voices)
    let filtered_google: VoicesCatalogResponse = client
        .get(format!("{base}/voices?agent_filtered=true"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(filtered_google.preferred_voice_provider, "google_chirp");
    assert_eq!(filtered_google.voices.len(), 4);
    assert!(
        filtered_google
            .voices
            .iter()
            .all(|v| voxloop_core::is_google_chirp_voice(&v.id)),
        "expected only google_chirp voices, got: {:?}",
        filtered_google.voices
    );

    // 4. POST /messages under google_chirp:
    //    (a) no voice_id -> deterministic English Google Chirp voice (not nl-NL, not local)
    let mut no_voice_req = sample_create_req(MessageMode::Notify, "Auto voice under chirp policy.");
    no_voice_req.agent_peer = "agy-chirp-auto-1111".to_string();
    no_voice_req.voice_id = None;
    let msg_auto: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&no_voice_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        voxloop_core::is_google_chirp_voice(&msg_auto.message.voice_id),
        "expected google_chirp voice, got {}",
        msg_auto.message.voice_id
    );
    assert!(
        msg_auto.message.voice_id.starts_with("en-"),
        "expected English Chirp voice, got {}",
        msg_auto.message.voice_id
    );
    // Intro voice stays strictly user-controlled (local nova_warm synthesized intro)
    assert!(msg_auto.message.intro_audio_url.is_some());
    assert!(
        qwen_calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c["voice"].as_str() == Some("nova_warm")),
        "expected user-configured intro_voice nova_warm to stay local"
    );

    //    (b) agent requests local voice `bm_george` -> rerouted to deterministic English Chirp voice
    let mut local_req = sample_create_req(MessageMode::Notify, "Agent asked for bm_george.");
    local_req.agent_peer = "agy-chirp-auto-1111".to_string();
    local_req.voice_id = Some("bm_george".to_string());
    let msg_rerouted: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&local_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        msg_rerouted.message.voice_id, msg_auto.message.voice_id,
        "same peer should deterministically map to the same English Chirp voice"
    );

    //    (c) agent requests an explicit Chirp voice -> honored directly
    let mut explicit_chirp_req =
        sample_create_req(MessageMode::Notify, "Agent asked for Puck.");
    explicit_chirp_req.agent_peer = "agy-chirp-explicit-2222".to_string();
    explicit_chirp_req.voice_id = Some("en-US-Chirp3-HD-Puck".to_string());
    let msg_explicit_chirp: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&explicit_chirp_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(msg_explicit_chirp.message.voice_id, "en-US-Chirp3-HD-Puck");

    //    (d) explicit user per-session UI pin to a local voice IS STILL HONORED!
    let _: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            session_voice: Some(SessionVoiceUpdate {
                peer: "agy-pinned-local-3333".to_string(),
                voice_id: Some("uk_london_male".to_string()),
            }),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let mut pinned_req = sample_create_req(MessageMode::Notify, "Pinned session speaks local.");
    pinned_req.agent_peer = "agy-pinned-local-3333".to_string();
    pinned_req.voice_id = Some("en-US-Chirp3-HD-Puck".to_string());
    let msg_pinned: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&pinned_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        msg_pinned.message.voice_id, "uk_london_male",
        "manual per-session voice pin must take precedence over preferred_voice_provider"
    );

    // 5. Switch preferred_voice_provider = "local"
    let set_local: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            preferred_voice_provider: Some("local".to_string()),
            session_voice: Some(SessionVoiceUpdate {
                peer: "agy-pinned-chirp-4444".to_string(),
                voice_id: Some("en-GB-Chirp3-HD-Charon".to_string()),
            }),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(set_local.preferred_voice_provider, "local");

    // GET /voices?agent_filtered=true returns ONLY local voices
    let filtered_local: VoicesCatalogResponse = client
        .get(format!("{base}/voices?agent_filtered=true"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(filtered_local.preferred_voice_provider, "local");
    assert_eq!(filtered_local.voices.len(), 2);
    assert!(
        filtered_local
            .voices
            .iter()
            .all(|v| !voxloop_core::is_google_chirp_voice(&v.id))
    );

    // Agent requesting a Chirp voice under "local" policy is rerouted to a local catalog voice
    let mut chirp_under_local_req =
        sample_create_req(MessageMode::Notify, "Chirp requested while local preferred.");
    chirp_under_local_req.agent_peer = "agy-local-reroute-5555".to_string();
    chirp_under_local_req.voice_id = Some("en-GB-Chirp3-HD-Charon".to_string());
    let msg_local_rerouted: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&chirp_under_local_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        matches!(
            msg_local_rerouted.message.voice_id.as_str(),
            "uk_london_male" | "nova_warm"
        ),
        "expected reroute to local catalog voice, got {}",
        msg_local_rerouted.message.voice_id
    );

    // Manual per-session pin to Chirp is still honored under "local" policy
    let mut pinned_chirp_req =
        sample_create_req(MessageMode::Notify, "Pinned session speaks Chirp.");
    pinned_chirp_req.agent_peer = "agy-pinned-chirp-4444".to_string();
    pinned_chirp_req.voice_id = None;
    let msg_pinned_chirp: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&pinned_chirp_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(msg_pinned_chirp.message.voice_id, "en-GB-Chirp3-HD-Charon");

    // 6. Switch back to "all" -> agent_filtered returns all 6 voices and explicit bm_george passes through
    let set_all: VoicesCatalogResponse = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            preferred_voice_provider: Some("all".to_string()),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(set_all.preferred_voice_provider, "all");

    let filtered_all: VoicesCatalogResponse = client
        .get(format!("{base}/voices?agent_filtered=true"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(filtered_all.voices.len(), 6);

    let mut all_req = sample_create_req(MessageMode::Notify, "Explicit bm_george under all.");
    all_req.agent_peer = "agy-all-6666".to_string();
    all_req.voice_id = Some("bm_george".to_string());
    let msg_all: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .json(&all_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(msg_all.message.voice_id, "bm_george");

    // 7. Safety fallback: on a local-only server (no Google Chirp configured),
    //    GET /voices?agent_filtered=true with preferred_voice_provider="google_chirp"
    //    must NEVER return an empty catalog.
    let tmp_local_only = TempDir::new().unwrap();
    let local_cfg = test_config(&tmp_local_only, None, TtsProviderKind::None);
    let local_store = Store::open(&local_cfg.db_path(), &local_cfg.audio_dir()).unwrap();
    local_store
        .set_preferred_voice_provider("google_chirp")
        .unwrap();
    let local_push =
        WebPushManager::load_or_generate(&local_store, local_cfg.vapid_subject.clone()).unwrap();
    let local_stt = Arc::new(SttService::new(&local_cfg));
    let local_state = AppState::with_components(local_cfg, local_store, None, local_stt, local_push)
        .with_agent_bus_enabled(false);
    let local_app = build_router(local_state);
    let resp = local_app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("{API_PREFIX}/voices?agent_filtered=true"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let fallback_catalog: VoicesCatalogResponse = read_json(resp).await;
    assert_eq!(fallback_catalog.preferred_voice_provider, "google_chirp");
    assert!(
        !fallback_catalog.voices.is_empty(),
        "agent_filtered catalog must fall back instead of returning empty when no matching voices exist"
    );
}

#[tokio::test]
async fn pinned_waiting_messages_and_mark_all_read() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, None, TtsProviderKind::None);
    let state = AppState::from_config(config).unwrap();

    // Seed 2 older waiting messages followed by 6 newer resolved messages directly in Store
    let base_time = Utc::now() - chrono::Duration::minutes(20);
    let make_msg = |id: &str, mode: MessageMode, status: MessageStatus, offset_secs: i64| {
        let created_at = base_time + chrono::Duration::seconds(offset_secs);
        VoiceMessage {
            id: id.to_string(),
            mode,
            status,
            agent_peer: "agent-alpha".to_string(),
            harness: HarnessKind::Claude,
            host: "dev-box".to_string(),
            project: "demo-repo".to_string(),
            session_title: Some("Queue Pin Test".to_string()),
            sender_nickname: None,
            spoken_text: format!("Message {id}"),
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
            reply_text: (status == MessageStatus::Replied).then(|| "Done".to_string()),
            reply_via: (status == MessageStatus::Replied).then_some(ReplyVia::Text),
            reply_attachments: Vec::new(),
            created_at,
            replied_at: (status != MessageStatus::Waiting).then_some(created_at),
        }
    };

    state
        .store
        .insert_message(&make_msg(
            "msg-old-wait-ask",
            MessageMode::Ask,
            MessageStatus::Waiting,
            0,
        ))
        .unwrap();
    state
        .store
        .insert_message(&make_msg(
            "msg-old-wait-notify",
            MessageMode::Notify,
            MessageStatus::Waiting,
            10,
        ))
        .unwrap();

    for i in 1..=6 {
        let status = if i % 2 == 0 {
            MessageStatus::Replied
        } else {
            MessageStatus::Dismissed
        };
        state
            .store
            .insert_message(&make_msg(
                &format!("msg-new-resolved-{i}"),
                MessageMode::Notify,
                status,
                100 + i * 10,
            ))
            .unwrap();
    }

    // Store::list_messages(None, 5) MUST pin the 2 older waiting messages first (newest waiting first)
    // followed by the 3 newest resolved messages.
    let top5 = state.store.list_messages(None, 5).unwrap();
    assert_eq!(top5.len(), 5);
    assert_eq!(top5[0].id, "msg-old-wait-notify");
    assert_eq!(top5[1].id, "msg-old-wait-ask");
    assert_eq!(top5[2].id, "msg-new-resolved-6");
    assert_eq!(top5[3].id, "msg-new-resolved-5");
    assert_eq!(top5[4].id, "msg-new-resolved-4");
    assert_eq!(state.store.count_waiting().unwrap(), 2);

    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let base = format!("http://{addr}{API_PREFIX}");
    let client = reqwest::Client::new();

    // HTTP GET /messages?limit=5 mirrors the pinned waiting ordering
    let http_top5: Vec<VoiceMessage> = client
        .get(format!("{base}/messages?limit=5"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(http_top5.len(), 5);
    assert_eq!(http_top5[0].id, "msg-old-wait-notify");
    assert_eq!(http_top5[1].id, "msg-old-wait-ask");

    // Connect SSE stream and verify initial snapshot has unread_count == 2
    let mut sse_resp = client.get(format!("{base}/stream")).send().await.unwrap();
    assert_eq!(sse_resp.status(), 200);
    match next_sse_data_event(&mut sse_resp).await {
        StreamEvent::QueueSnapshot {
            messages,
            unread_count,
            ..
        } => {
            assert_eq!(unread_count, 2);
            assert_eq!(messages[0].id, "msg-old-wait-notify");
            assert_eq!(messages[1].id, "msg-old-wait-ask");
        }
        other => panic!("expected initial QueueSnapshot, got: {other:?}"),
    }

    // Start a blocking /wait on the waiting Ask message
    let wait_client = client.clone();
    let wait_url = format!("{base}/messages/msg-old-wait-ask/wait?timeout=15");
    let wait_task = tokio::spawn(async move {
        let resp = wait_client.get(&wait_url).send().await.unwrap();
        assert_eq!(resp.status(), 200);
        resp.json::<WaitResponse>().await.unwrap()
    });
    tokio::time::sleep(Duration::from_millis(60)).await;

    // Cross-site POST /messages/mark-all-read must be rejected with 403 Forbidden
    let csrf_resp = client
        .post(format!("{base}/messages/mark-all-read"))
        .header("sec-fetch-site", "cross-site")
        .send()
        .await
        .unwrap();
    assert_eq!(csrf_resp.status(), StatusCode::FORBIDDEN);
    assert_eq!(state.store.count_waiting().unwrap(), 2);

    // Same-origin POST /messages/mark-all-read dismisses all waiting messages
    let mark_resp = client
        .post(format!("{base}/messages/mark-all-read"))
        .header("sec-fetch-site", "same-origin")
        .send()
        .await
        .unwrap();
    assert_eq!(mark_resp.status(), StatusCode::OK);
    let body: MarkAllReadResponse = mark_resp.json().await.unwrap();
    assert_eq!(
        body,
        MarkAllReadResponse {
            dismissed_count: 2,
            unread_count: 0,
        }
    );
    assert_eq!(state.store.count_waiting().unwrap(), 0);

    // Waiting Ask long-poller must wake cleanly with Dismissed status
    let wait_res = tokio::time::timeout(Duration::from_secs(3), wait_task)
        .await
        .expect("ask waiter did not wake after mark-all-read")
        .unwrap();
    assert!(!wait_res.timed_out);
    assert_eq!(wait_res.id, "msg-old-wait-ask");
    assert_eq!(wait_res.status, MessageStatus::Dismissed);
    assert!(wait_res.replied_at.is_some());

    // Connected SSE client must receive updated QueueSnapshot with unread_count == 0
    match next_sse_data_event(&mut sse_resp).await {
        StreamEvent::QueueSnapshot {
            messages,
            unread_count,
            ..
        } => {
            assert_eq!(unread_count, 0);
            assert!(
                messages.iter().all(|m| m.status != MessageStatus::Waiting),
                "no message should remain waiting after mark-all-read"
            );
            let old_ask = messages.iter().find(|m| m.id == "msg-old-wait-ask").unwrap();
            assert_eq!(old_ask.status, MessageStatus::Dismissed);
            assert!(old_ask.replied_at.is_some());
        }
        other => panic!("expected QueueSnapshot after mark-all-read, got: {other:?}"),
    }

    // Idempotent second call reports 0 dismissed and 0 unread
    let second_resp: MarkAllReadResponse = client
        .post(format!("{base}/messages/mark-all-read"))
        .header("sec-fetch-site", "same-origin")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        second_resp,
        MarkAllReadResponse {
            dismissed_count: 0,
            unread_count: 0,
        }
    );
}

fn minimal_png_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    buf.extend_from_slice(&13u32.to_be_bytes());
    buf.extend_from_slice(b"IHDR");
    buf.extend_from_slice(&width.to_be_bytes());
    buf.extend_from_slice(&height.to_be_bytes());
    buf.extend_from_slice(&[8, 6, 0, 0, 0]);
    buf.extend_from_slice(&[0, 0, 0, 0]);
    buf.extend_from_slice(&0u32.to_be_bytes());
    buf.extend_from_slice(b"IEND");
    buf.extend_from_slice(&[0xAE, 0x42, 0x60, 0x82]);
    buf
}

fn minimal_jpeg_bytes(width: u16, height: u16) -> Vec<u8> {
    let mut buf = vec![0xFF, 0xD8, 0xFF, 0xC0];
    buf.extend_from_slice(&11u16.to_be_bytes());
    buf.push(8);
    buf.extend_from_slice(&height.to_be_bytes());
    buf.extend_from_slice(&width.to_be_bytes());
    buf.extend_from_slice(&[1, 1, 0x11, 0, 0xFF, 0xD9]);
    buf
}

#[tokio::test]
async fn screenshot_attachments_upload_validation_dispatch_reply_and_prune() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, Some("att-secret"), TtsProviderKind::None);
    let state = AppState::from_config(config)
        .unwrap()
        .with_agent_bus_enabled(false);
    let store_handle = state.store.clone();
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");
    let auth = "Bearer att-secret";

    // 1. Upload valid PNG via multipart "file" field -> 201 Created
    let png = minimal_png_bytes(64, 48);
    let boundary = "----voxloop-test-boundary";
    let mut multipart_body = Vec::new();
    multipart_body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"shot.png\"\r\nContent-Type: image/png\r\n\r\n"
        )
        .as_bytes(),
    );
    multipart_body.extend_from_slice(&png);
    multipart_body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let upload_resp = client
        .post(format!("{base}/attachments"))
        .header("sec-fetch-site", "same-origin")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(multipart_body)
        .send()
        .await
        .unwrap();
    assert_eq!(upload_resp.status(), StatusCode::CREATED);
    let uploaded: UploadAttachmentResponse = upload_resp.json().await.unwrap();
    assert!(uploaded.id.starts_with("att-"));
    assert_eq!(uploaded.url, format!("{API_PREFIX}/attachments/{}", uploaded.id));
    assert_eq!(uploaded.mime, "image/png");
    assert_eq!(uploaded.width, Some(64));
    assert_eq!(uploaded.height, Some(48));
    assert_eq!(uploaded.bytes, png.len() as u64);
    assert_eq!(uploaded.filename.as_deref(), Some("shot.png"));

    // 2. Upload valid JPEG via raw Content-Type: image/jpeg -> 201 Created
    let jpg = minimal_jpeg_bytes(320, 240);
    let raw_resp = client
        .post(format!("{base}/attachments"))
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "image/jpeg")
        .body(jpg.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(raw_resp.status(), StatusCode::CREATED);
    let uploaded_jpg: UploadAttachmentResponse = raw_resp.json().await.unwrap();
    assert_eq!(uploaded_jpg.mime, "image/jpeg");
    assert_eq!(uploaded_jpg.width, Some(320));
    assert_eq!(uploaded_jpg.height, Some(240));
    assert_eq!(uploaded_jpg.bytes, jpg.len() as u64);

    // 3. Reject empty payload with 400 Bad Request, and never trust spoofed Content-Type: image/png
    let empty_resp = client
        .post(format!("{base}/attachments"))
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "image/png")
        .body(Vec::<u8>::new())
        .send()
        .await
        .unwrap();
    assert_eq!(empty_resp.status(), StatusCode::BAD_REQUEST);

    let spoofed_resp = client
        .post(format!("{base}/attachments"))
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "image/png")
        .body(b"<html>not actually a png</html>".to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(spoofed_resp.status(), StatusCode::CREATED);
    let spoofed_att: UploadAttachmentResponse = spoofed_resp.json().await.unwrap();
    assert_eq!(spoofed_att.mime, "text/plain");
    assert_eq!(spoofed_att.width, None);
    assert_eq!(spoofed_att.height, None);

    // 4. Reject cross-site upload -> 403 Forbidden
    let csrf_resp = client
        .post(format!("{base}/attachments"))
        .header("sec-fetch-site", "cross-site")
        .header(header::CONTENT_TYPE, "image/png")
        .body(png.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(csrf_resp.status(), StatusCode::FORBIDDEN);

    // 5. Fetch attachment back via GET /attachments/{id} with exact bytes & security headers
    let fetched = client
        .get(format!("{base}/attachments/{}", uploaded.id))
        .send()
        .await
        .unwrap();
    assert_eq!(fetched.status(), StatusCode::OK);
    assert_eq!(
        fetched.headers().get(header::CONTENT_TYPE).unwrap(),
        "image/png"
    );
    assert_eq!(
        fetched.headers().get(header::CACHE_CONTROL).unwrap(),
        "private, max-age=604800"
    );
    assert_eq!(
        fetched.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
        "nosniff"
    );
    assert_eq!(
        fetched.headers().get(header::CONTENT_SECURITY_POLICY).unwrap(),
        "default-src 'none'; sandbox"
    );
    assert_eq!(
        fetched.headers().get(header::CONTENT_DISPOSITION).unwrap(),
        "inline; filename=\"shot.png\""
    );
    let fetched_bytes = fetched.bytes().await.unwrap();
    assert_eq!(&fetched_bytes[..], &png[..]);

    // Invalid ID format -> 400; unknown valid ID -> 404
    let bad_id_resp = client
        .get(format!("{base}/attachments/att-bad..id"))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_id_resp.status(), StatusCode::BAD_REQUEST);
    let missing_resp = client
        .get(format!("{base}/attachments/att-01NOTFOUND00000000000000"))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_resp.status(), StatusCode::NOT_FOUND);

    // 6. Upload 3 more PNGs to verify 4-attachment cap + dedup + unknown-ID skip on dispatch/send
    let mut extra_ids = Vec::new();
    for i in 0..3u32 {
        let r: UploadAttachmentResponse = client
            .post(format!("{base}/attachments"))
            .header(header::CONTENT_TYPE, "image/png")
            .body(minimal_png_bytes(10 + i, 20 + i))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        extra_ids.push(r.id);
    }

    let send_resp = client
        .post(format!("{base}/dispatch/send"))
        .header("sec-fetch-site", "same-origin")
        .json(&DispatchSendRequest {
            peer: "agy-shot-1234".to_string(),
            source: SessionSource::Voxloop,
            text: "Inspect these screenshots".to_string(),
            device_id: Some("desktop-1".to_string()),
            attachment_ids: vec![
                uploaded.id.clone(),
                uploaded.id.clone(), // duplicate should be skipped
                "att-01UNKNOWN000000000000000".to_string(), // unknown should be skipped
                uploaded_jpg.id.clone(),
                extra_ids[0].clone(),
                extra_ids[1].clone(),
                extra_ids[2].clone(), // 5th distinct valid ID must be capped at 4
            ],
        })
        .send()
        .await
        .unwrap();
    assert_eq!(send_resp.status(), StatusCode::OK);

    // wait_for_session_dispatch returns the 4 deduplicated AttachmentRefs in order
    let waited: DispatchWaitResponse = client
        .get(format!("{base}/sessions/agy-shot-1234/wait?timeout=5"))
        .header(header::AUTHORIZATION, auth)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!waited.timed_out);
    assert_eq!(waited.dispatches.len(), 1);
    let disp_atts = &waited.dispatches[0].attachments;
    assert_eq!(disp_atts.len(), 4);
    assert_eq!(disp_atts[0].id, uploaded.id);
    assert_eq!(disp_atts[0].width, Some(64));
    assert_eq!(disp_atts[0].height, Some(48));
    assert_eq!(disp_atts[1].id, uploaded_jpg.id);
    assert_eq!(disp_atts[2].id, extra_ids[0]);
    assert_eq!(disp_atts[3].id, extra_ids[1]);

    // GET /dispatches also returns persisted attachments
    let history: Vec<SentDispatchItem> = client
        .get(format!("{base}/dispatches"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(history[0].attachments.len(), 4);
    assert_eq!(history[0].attachments[0].id, uploaded.id);

    // 7. Attach screenshot to Ask message reply -> persisted on message & returned by /wait
    let created_ask: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .header(header::AUTHORIZATION, auth)
        .json(&sample_create_req(MessageMode::Ask, "Which error do you see?"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let ask_reply: ReplyResponse = client
        .post(format!("{base}/messages/{}/reply", created_ask.message.id))
        .header("sec-fetch-site", "same-origin")
        .json(&ReplyRequest {
            text: "See attached".to_string(),
            via: ReplyVia::Text,
            device_id: Some("desktop-1".to_string()),
            attachment_ids: vec![uploaded.id.clone()],
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ask_reply.message.reply_attachments.len(), 1);
    assert_eq!(ask_reply.message.reply_attachments[0].id, uploaded.id);

    let ask_wait: WaitResponse = client
        .get(format!(
            "{base}/messages/{}/wait?timeout=1s",
            created_ask.message.id
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ask_wait.reply_attachments.len(), 1);
    assert_eq!(ask_wait.reply_attachments[0].id, uploaded.id);

    // 8. Attach screenshot to Notify message reply -> forwarded onto agent's dispatch queue
    let mut notify_req = sample_create_req(MessageMode::Notify, "Build complete.");
    notify_req.agent_peer = "agy-notify-shot".to_string();
    let created_notify: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .header(header::AUTHORIZATION, auth)
        .json(&notify_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let notify_reply: ReplyResponse = client
        .post(format!(
            "{base}/messages/{}/reply",
            created_notify.message.id
        ))
        .header("sec-fetch-site", "same-origin")
        .json(&ReplyRequest {
            text: "Look at this layout".to_string(),
            via: ReplyVia::Text,
            device_id: Some("desktop-1".to_string()),
            attachment_ids: vec![uploaded_jpg.id.clone()],
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(notify_reply.message.reply_attachments.len(), 1);
    assert_eq!(notify_reply.message.reply_attachments[0].id, uploaded_jpg.id);

    let notify_wait: DispatchWaitResponse = client
        .get(format!("{base}/sessions/agy-notify-shot/wait?timeout=5"))
        .header(header::AUTHORIZATION, auth)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(notify_wait.dispatches.len(), 1);
    assert_eq!(notify_wait.dispatches[0].attachments.len(), 1);
    assert_eq!(notify_wait.dispatches[0].attachments[0].id, uploaded_jpg.id);

    // 9. Store prune_old_attachments removes expired rows while keeping fresh rows
    let old_ts = Utc::now().timestamp_millis() - (8 * 24 * 60 * 60 * 1_000);
    store_handle
        .insert_attachment(
            "att-01OLDROW",
            "png",
            "image/png",
            Some(10),
            Some(10),
            42,
            None,
            old_ts,
        )
        .unwrap();
    let cutoff = Utc::now().timestamp_millis() - (7 * 24 * 60 * 60 * 1_000);
    let pruned = store_handle.prune_old_attachments(cutoff).unwrap();
    assert_eq!(pruned, vec![("att-01OLDROW".to_string(), "png".to_string())]);
    assert!(store_handle.get_attachment("att-01OLDROW").unwrap().is_none());
    assert!(store_handle.get_attachment(&uploaded.id).unwrap().is_some());
}

fn build_multipart_file_body(
    boundary: &str,
    filename: &str,
    content_type: &str,
    payload: &[u8],
) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(payload);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

#[tokio::test]
async fn broad_developer_attachments_pdf_html_mp4_apk_exe_security_and_migration() {
    // 1. Verify idempotent ALTER TABLE migration for pre-existing attachments table without filename column
    let mig_tmp = TempDir::new().unwrap();
    let mig_db = mig_tmp.path().join("legacy_att.db");
    {
        let conn = rusqlite::Connection::open(&mig_db).unwrap();
        conn.execute_batch(
            "CREATE TABLE attachments (
                id TEXT PRIMARY KEY,
                ext TEXT NOT NULL,
                mime TEXT NOT NULL,
                width INTEGER,
                height INTEGER,
                bytes INTEGER NOT NULL,
                created_at INTEGER NOT NULL
            );
            INSERT INTO attachments (id, ext, mime, width, height, bytes, created_at)
            VALUES ('att-01LEGACY', 'png', 'image/png', 100, 80, 512, 1700000000000);",
        )
        .unwrap();
    }
    let mig_store = Store::open(&mig_db, &mig_tmp.path().join("audio")).unwrap();
    let legacy_att = mig_store.get_attachment("att-01LEGACY").unwrap().unwrap();
    assert_eq!(legacy_att.filename, None);
    assert_eq!(legacy_att.mime, "image/png");

    // 2. Boot server and exercise PDF, HTML, MP4, APK, EXE, JSON uploads + security headers + dispatch
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, Some("dev-att-secret"), TtsProviderKind::None);
    let state = AppState::from_config(config)
        .unwrap()
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");
    let auth = "Bearer dev-att-secret";
    let boundary = "----voxloop-broad-att-boundary";

    // PDF with path-traversal filename -> sanitized basename + served inline
    let pdf_bytes = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\n%%EOF".to_vec();
    let pdf_up: UploadAttachmentResponse = client
        .post(format!("{base}/attachments"))
        .header("sec-fetch-site", "same-origin")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(build_multipart_file_body(
            boundary,
            "../../spec.pdf",
            "application/pdf",
            &pdf_bytes,
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pdf_up.mime, "application/pdf");
    assert_eq!(pdf_up.filename.as_deref(), Some("spec.pdf"));
    assert_eq!(pdf_up.width, None);
    assert_eq!(pdf_up.height, None);

    let pdf_get = client
        .get(format!("{base}/attachments/{}", pdf_up.id))
        .send()
        .await
        .unwrap();
    assert_eq!(pdf_get.status(), StatusCode::OK);
    assert_eq!(
        pdf_get.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/pdf"
    );
    assert_eq!(
        pdf_get.headers().get(header::CONTENT_DISPOSITION).unwrap(),
        "inline; filename=\"spec.pdf\""
    );
    assert_eq!(
        pdf_get.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
        "nosniff"
    );
    assert_eq!(
        pdf_get.headers().get(header::CONTENT_SECURITY_POLICY).unwrap(),
        "default-src 'none'; sandbox"
    );
    assert_eq!(&pdf_get.bytes().await.unwrap()[..], &pdf_bytes[..]);

    // HTML -> NEVER served as active inline text/html! Must be text/plain + attachment + CSP sandbox
    let html_bytes = b"<!doctype html><html><body><script>alert(1)</script></body></html>".to_vec();
    let html_up: UploadAttachmentResponse = client
        .post(format!("{base}/attachments"))
        .header("sec-fetch-site", "same-origin")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(build_multipart_file_body(
            boundary,
            "index.html",
            "text/html",
            &html_bytes,
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(html_up.mime, "text/html");
    assert_eq!(html_up.filename.as_deref(), Some("index.html"));

    let html_get = client
        .get(format!("{base}/attachments/{}", html_up.id))
        .send()
        .await
        .unwrap();
    assert_eq!(html_get.status(), StatusCode::OK);
    assert_eq!(
        html_get.headers().get(header::CONTENT_TYPE).unwrap(),
        "text/plain; charset=utf-8"
    );
    assert_eq!(
        html_get.headers().get(header::CONTENT_DISPOSITION).unwrap(),
        "attachment; filename=\"index.html\""
    );
    assert_eq!(
        html_get.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
        "nosniff"
    );
    assert_eq!(
        html_get.headers().get(header::CONTENT_SECURITY_POLICY).unwrap(),
        "default-src 'none'; sandbox"
    );
    assert_eq!(&html_get.bytes().await.unwrap()[..], &html_bytes[..]);

    // MP4 video -> served inline with video/mp4
    let mp4_bytes = b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isommp41".to_vec();
    let mp4_up: UploadAttachmentResponse = client
        .post(format!("{base}/attachments"))
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "video/mp4")
        .header("x-filename", "demo.mp4")
        .body(mp4_bytes.clone())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(mp4_up.mime, "video/mp4");
    assert_eq!(mp4_up.filename.as_deref(), Some("demo.mp4"));

    let mp4_get = client
        .get(format!("{base}/attachments/{}", mp4_up.id))
        .send()
        .await
        .unwrap();
    assert_eq!(mp4_get.status(), StatusCode::OK);
    assert_eq!(
        mp4_get.headers().get(header::CONTENT_TYPE).unwrap(),
        "video/mp4"
    );
    assert_eq!(
        mp4_get.headers().get(header::CONTENT_DISPOSITION).unwrap(),
        "inline; filename=\"demo.mp4\""
    );
    assert_eq!(
        mp4_get.headers().get(header::CONTENT_SECURITY_POLICY).unwrap(),
        "default-src 'none'; sandbox"
    );

    // APK (PK\x03\x04 + ../../evil.apk) -> sanitized filename + attachment disposition
    let apk_bytes = b"PK\x03\x04\x14\x00\x00\x00\x08\x00AndroidManifest.xml".to_vec();
    let apk_up: UploadAttachmentResponse = client
        .post(format!("{base}/attachments"))
        .header("sec-fetch-site", "same-origin")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(build_multipart_file_body(
            boundary,
            "../../evil.apk",
            "application/octet-stream",
            &apk_bytes,
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(apk_up.mime, "application/vnd.android.package-archive");
    assert_eq!(apk_up.filename.as_deref(), Some("evil.apk"));

    let apk_get = client
        .get(format!("{base}/attachments/{}", apk_up.id))
        .send()
        .await
        .unwrap();
    assert_eq!(apk_get.status(), StatusCode::OK);
    assert_eq!(
        apk_get.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/vnd.android.package-archive"
    );
    assert_eq!(
        apk_get.headers().get(header::CONTENT_DISPOSITION).unwrap(),
        "attachment; filename=\"evil.apk\""
    );
    assert_eq!(
        apk_get.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
        "nosniff"
    );
    assert_eq!(
        apk_get.headers().get(header::CONTENT_SECURITY_POLICY).unwrap(),
        "default-src 'none'; sandbox"
    );

    // Generic .exe binary -> application/octet-stream + attachment disposition
    let exe_bytes = b"MZ\x90\x00\x03\x00\x00\x00PE\x00\x00".to_vec();
    let exe_up: UploadAttachmentResponse = client
        .post(format!("{base}/attachments"))
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header("x-filename", "setup.exe")
        .body(exe_bytes.clone())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(exe_up.mime, "application/octet-stream");
    assert_eq!(exe_up.filename.as_deref(), Some("setup.exe"));

    let exe_get = client
        .get(format!("{base}/attachments/{}", exe_up.id))
        .send()
        .await
        .unwrap();
    assert_eq!(exe_get.status(), StatusCode::OK);
    assert_eq!(
        exe_get.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/octet-stream"
    );
    assert_eq!(
        exe_get.headers().get(header::CONTENT_DISPOSITION).unwrap(),
        "attachment; filename=\"setup.exe\""
    );

    // JSON doc via raw body -> application/json + inline
    let json_bytes = br#"{"release":"v2","ok":true}"#.to_vec();
    let json_up: UploadAttachmentResponse = client
        .post(format!("{base}/attachments"))
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-filename", "release.json")
        .body(json_bytes.clone())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(json_up.mime, "application/json");
    assert_eq!(json_up.filename.as_deref(), Some("release.json"));

    // Empty multipart payload rejected with 400 Bad Request
    let empty_mp = client
        .post(format!("{base}/attachments"))
        .header("sec-fetch-site", "same-origin")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(build_multipart_file_body(
            boundary,
            "empty.txt",
            "text/plain",
            b"",
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(empty_mp.status(), StatusCode::BAD_REQUEST);

    // Attach PDF + JSON + APK + HTML to a dispatch and verify agent wait returns full metadata
    let send_resp = client
        .post(format!("{base}/dispatch/send"))
        .header("sec-fetch-site", "same-origin")
        .json(&DispatchSendRequest {
            peer: "agy-docs-9999".to_string(),
            source: SessionSource::Voxloop,
            text: "Review build artifacts".to_string(),
            device_id: Some("desktop-1".to_string()),
            attachment_ids: vec![
                pdf_up.id.clone(),
                json_up.id.clone(),
                apk_up.id.clone(),
                html_up.id.clone(),
            ],
        })
        .send()
        .await
        .unwrap();
    assert_eq!(send_resp.status(), StatusCode::OK);

    let waited: DispatchWaitResponse = client
        .get(format!("{base}/sessions/agy-docs-9999/wait?timeout=5"))
        .header(header::AUTHORIZATION, auth)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!waited.timed_out);
    assert_eq!(waited.dispatches.len(), 1);
    let atts = &waited.dispatches[0].attachments;
    assert_eq!(atts.len(), 4);
    assert_eq!(atts[0].id, pdf_up.id);
    assert_eq!(atts[0].filename.as_deref(), Some("spec.pdf"));
    assert_eq!(atts[0].mime, "application/pdf");
    assert_eq!(atts[1].id, json_up.id);
    assert_eq!(atts[1].filename.as_deref(), Some("release.json"));
    assert_eq!(atts[1].mime, "application/json");
    assert_eq!(atts[2].id, apk_up.id);
    assert_eq!(atts[2].filename.as_deref(), Some("evil.apk"));
    assert_eq!(atts[2].mime, "application/vnd.android.package-archive");
    assert_eq!(atts[3].id, html_up.id);
    assert_eq!(atts[3].filename.as_deref(), Some("index.html"));
    assert_eq!(atts[3].mime, "text/html");
}

#[tokio::test]
async fn device_online_status_follows_sse_stream_and_sorts_online_first() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, None, TtsProviderKind::None);
    let state = AppState::from_config(config).unwrap().with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    for (id, label, platform) in [
        ("desktop-1", "Linux Desktop", "linux"),
        ("web-1", "Web Tab", "web"),
    ] {
        let dev: DeviceInfo = client
            .post(format!("{base}/devices/register"))
            .json(&RegisterDeviceRequest {
                device_id: id.to_string(),
                label: label.to_string(),
                platform: platform.to_string(),
                app_version: None,
                version_code: None,
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!dev.online);
    }

    // Claim active speaker on desktop-1 while both are offline -> desktop-1 sorts first.
    let devices: Vec<DeviceInfo> = client
        .post(format!("{base}/devices/active-speaker"))
        .json(&ActiveSpeakerRequest {
            device_id: "desktop-1".to_string(),
            label: None,
            platform: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(devices[0].device_id, "desktop-1");
    assert!(!devices[0].online);
    assert!(!devices[1].online);

    // Connect SSE stream for web-1 -> QueueSnapshot & REST endpoints mark web-1 online and sort it first.
    let mut sse_resp = client
        .get(format!("{base}/stream?device_id=web-1"))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);
    let first_chunk = tokio::time::timeout(Duration::from_secs(3), sse_resp.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let chunk_text = String::from_utf8_lossy(&first_chunk);
    let data_line = chunk_text
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .expect("expected SSE data line");
    let snapshot: StreamEvent = serde_json::from_str(data_line).unwrap();
    match snapshot {
        StreamEvent::QueueSnapshot { devices, .. } => {
            assert_eq!(devices.len(), 2);
            assert_eq!(devices[0].device_id, "web-1");
            assert!(devices[0].online);
            assert_eq!(devices[1].device_id, "desktop-1");
            assert!(!devices[1].online);
            assert!(devices[1].is_active_speaker);
        }
        other => panic!("expected QueueSnapshot, got {other:?}"),
    }

    let listed: Vec<DeviceInfo> = client
        .get(format!("{base}/devices"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listed[0].device_id, "web-1");
    assert!(listed[0].online);
    assert_eq!(listed[1].device_id, "desktop-1");
    assert!(!listed[1].online);

    let reregistered: DeviceInfo = client
        .post(format!("{base}/devices/register"))
        .json(&RegisterDeviceRequest {
            device_id: "web-1".to_string(),
            label: "Web Tab".to_string(),
            platform: "web".to_string(),
            app_version: None,
            version_code: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(reregistered.online);

    let dnd_dev: DeviceInfo = client
        .post(format!("{base}/devices/dnd"))
        .json(&DndRequest {
            device_id: "web-1".to_string(),
            enabled: true,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(dnd_dev.online);
    assert!(dnd_dev.dnd_enabled);

    // Drop the SSE stream and wait for the server to detect disconnect.
    drop(sse_resp);
    let mut went_offline = false;
    for _ in 0..40 {
        let listed: Vec<DeviceInfo> = client
            .get(format!("{base}/devices"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if listed.iter().all(|d| !d.online) && listed[0].device_id == "desktop-1" {
            went_offline = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(went_offline, "web-1 should become offline after SSE disconnect");
}

#[tokio::test]
async fn device_auto_prune_removes_stale_offline_and_preserves_online() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, None, TtsProviderKind::None);
    let db_path = config.db_path();
    let state = AppState::from_config(config).unwrap().with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    for (id, label, platform) in [
        ("web-stale", "Closed Tab", "web"),
        ("desktop-stale", "Old Laptop", "linux"),
        ("desktop-recent", "Workstation", "linux"),
        ("web-online-old", "Pinned Tab", "web"),
        ("phone-online-old", "Phone", "android"),
    ] {
        let resp = client
            .post(format!("{base}/devices/register"))
            .json(&RegisterDeviceRequest {
                device_id: id.to_string(),
                label: label.to_string(),
                platform: platform.to_string(),
                app_version: None,
                version_code: None,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    // Hold open SSE streams for the two online devices before backdating timestamps.
    let mut sse_web = client
        .get(format!("{base}/stream?device_id=web-online-old"))
        .send()
        .await
        .unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(3), sse_web.chunk())
        .await
        .unwrap()
        .unwrap();
    let mut sse_phone = client
        .get(format!("{base}/stream?device_id=phone-online-old"))
        .send()
        .await
        .unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(3), sse_phone.chunk())
        .await
        .unwrap()
        .unwrap();

    // Backdate last_seen_at directly in SQLite.
    let now = Utc::now();
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        for (id, age) in [
            ("web-stale", chrono::Duration::minutes(6)),
            ("desktop-stale", chrono::Duration::hours(5)),
            ("desktop-recent", chrono::Duration::hours(2)),
            ("web-online-old", chrono::Duration::hours(6)),
            ("phone-online-old", chrono::Duration::hours(10)),
        ] {
            let ts = (now - age).to_rfc3339();
            conn.execute(
                "UPDATE devices SET last_seen_at = ?1 WHERE device_id = ?2",
                rusqlite::params![ts, id],
            )
            .unwrap();
        }
    }

    // GET /devices triggers auto-prune, keeps online + recent offline, removes stale offline.
    let devices: Vec<DeviceInfo> = client
        .get(format!("{base}/devices"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let by_id: HashMap<String, DeviceInfo> = devices
        .into_iter()
        .map(|d| (d.device_id.clone(), d))
        .collect();

    assert!(!by_id.contains_key("web-stale"));
    assert!(!by_id.contains_key("desktop-stale"));
    assert_eq!(by_id.get("desktop-recent").map(|d| d.online), Some(false));
    assert_eq!(by_id.get("web-online-old").map(|d| d.online), Some(true));
    assert_eq!(by_id.get("phone-online-old").map(|d| d.online), Some(true));

    // Registering a new device also triggers pruning of stale offline devices.
    let resp = client
        .post(format!("{base}/devices/register"))
        .json(&RegisterDeviceRequest {
            device_id: "web-stale-2".to_string(),
            label: "Stale Tab 2".to_string(),
            platform: "web".to_string(),
            app_version: None,
            version_code: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        let ts = (Utc::now() - chrono::Duration::minutes(7)).to_rfc3339();
        conn.execute(
            "UPDATE devices SET last_seen_at = ?1 WHERE device_id = ?2",
            rusqlite::params![ts, "web-stale-2"],
        )
        .unwrap();
    }
    let fresh: DeviceInfo = client
        .post(format!("{base}/devices/register"))
        .json(&RegisterDeviceRequest {
            device_id: "web-fresh".to_string(),
            label: "Fresh Tab".to_string(),
            platform: "web".to_string(),
            app_version: None,
            version_code: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(fresh.device_id, "web-fresh");

    // Verify register_device itself pruned web-stale-2 before any GET /devices call.
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        let stale_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM devices WHERE device_id = 'web-stale-2'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stale_count, 0, "register_device should prune stale offline web devices");
    }

    let devices_after: Vec<DeviceInfo> = client
        .get(format!("{base}/devices"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!devices_after.iter().any(|d| d.device_id == "web-stale-2"));
    assert!(devices_after.iter().any(|d| d.device_id == "web-fresh"));

    drop(sse_web);
    drop(sse_phone);
}

#[tokio::test]
async fn assigned_voice_and_style_hint_propagate_to_register_create_and_wait_responses() {

    let mock_tts = Router::new()
        .route(
            "/v1/audio/voices",
            get(|| async {
                Json(json!({
                    "active_model": "test-tts-1",
                    "voices": [
                        {
                            "id": "pirate_narrator",
                            "label": "Pirate Narrator",
                            "description": "Theatrical sea captain narrator",
                            "accent": "British",
                            "gender": "Male",
                            "style_hint": "Use light nautical phrasing like 'Ahoy!' while keeping updates short and accurate."
                        },
                        {
                            "id": "excited_announcer",
                            "label": "Excited Announcer",
                            "description": "High-energy sports announcer",
                            "accent": "American",
                            "gender": "Male",
                            "style_hint": "Deliver updates with upbeat stadium energy and crisp punchy sentences."
                        },
                        {
                            "id": "plain_studio",
                            "label": "Plain Studio",
                            "description": "Neutral studio voice",
                            "accent": "American",
                            "gender": "Female"
                        }
                    ]
                }))
            }),
        )
        .route(
            "/v1/audio/speech",
            post(|| async {
                (
                    [(header::CONTENT_TYPE, "audio/ogg;codecs=opus")],
                    b"FAKE-OPUS-AUDIO".to_vec(),
                )
            }),
        );

    let tts_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tts_addr = tts_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(tts_listener, mock_tts).await.unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let mut config = test_config(&tmp, Some("voice-hint-tok"), TtsProviderKind::OpenaiCompat);
    config.default_voice = Some("plain_studio".to_string());
    config.intro_voice = None;
    let store = Store::open(&config.db_path(), &config.audio_dir()).unwrap();
    let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone()).unwrap();
    let stt = Arc::new(SttService::new(&config));
    let tts: Arc<dyn TtsProvider> = Arc::new(OpenAiCompatProvider::new(
        format!("http://{tts_addr}"),
        None,
        "test-tts-1",
        Some("plain_studio".to_string()),
    ));
    let state = AppState::with_components(config, store, Some(tts), stt, push)
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");
    let auth = "Bearer voice-hint-tok";
    let peer = "agy-persona-1234";

    // 1. GET /voices preserves style_hint on persona voices and omits it on plain voices.
    let catalog_raw: Value = client
        .get(format!("{base}/voices"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let voices = catalog_raw["voices"].as_array().unwrap();
    let pirate = voices.iter().find(|v| v["id"] == "pirate_narrator").unwrap();
    assert_eq!(
        pirate["style_hint"],
        "Use light nautical phrasing like 'Ahoy!' while keeping updates short and accurate."
    );
    let plain = voices.iter().find(|v| v["id"] == "plain_studio").unwrap();
    assert!(plain.get("style_hint").is_none());

    // 2. Without a session override, default voice (plain_studio) reports assigned_voice + voice_label and omits voice_style_hint.
    let reg_plain_raw: Value = client
        .post(format!("{base}/sessions/register"))
        .header(header::AUTHORIZATION, auth)
        .json(&RegisterSessionRequest {
            peer: peer.to_string(),
            harness: HarnessKind::Agy,
            host: "dev-box".to_string(),
            project: "demo".to_string(),
            title: Some("Demo".to_string()),
            nickname: None,
            listening: true,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(reg_plain_raw["assigned_voice"], "plain_studio");
    assert_eq!(reg_plain_raw["voice_label"], "Plain Studio");
    assert!(reg_plain_raw.get("voice_style_hint").is_none());

    // 3. Pin session_voices[peer] = "pirate_narrator" -> register, create_message, and wait_dispatch all return assigned_voice + voice_label + voice_style_hint.
    let pin_resp = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            session_voice: Some(SessionVoiceUpdate {
                peer: peer.to_string(),
                voice_id: Some("pirate_narrator".to_string()),
            }),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(pin_resp.status(), StatusCode::OK);

    let reg_pirate: RoutableSession = client
        .post(format!("{base}/sessions/register"))
        .header(header::AUTHORIZATION, auth)
        .json(&RegisterSessionRequest {
            peer: peer.to_string(),
            harness: HarnessKind::Agy,
            host: "dev-box".to_string(),
            project: "demo".to_string(),
            title: Some("Demo".to_string()),
            nickname: None,
            listening: true,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(reg_pirate.assigned_voice.as_deref(), Some("pirate_narrator"));
    assert_eq!(reg_pirate.voice_label.as_deref(), Some("Pirate Narrator"));
    assert_eq!(
        reg_pirate.voice_style_hint.as_deref(),
        Some("Use light nautical phrasing like 'Ahoy!' while keeping updates short and accurate.")
    );

    let created_pirate: CreateMessageResponse = client
        .post(format!("{base}/messages"))
        .header(header::AUTHORIZATION, auth)
        .json(&CreateMessageRequest {
            mode: MessageMode::Notify,
            agent_peer: peer.to_string(),
            harness: HarnessKind::Agy,
            host: "dev-box".to_string(),
            project: "demo".to_string(),
            session_title: Some("Demo".to_string()),
            nickname: None,
            spoken_text: "Ahoy, tests passed cleanly.".to_string(),
            lang: "en".to_string(),
            voice_id: None,
            speed: None,
            choices: Vec::new(),
            links: Vec::new(),
            attachment_ids: Vec::new(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(created_pirate.message.voice_id, "pirate_narrator");
    assert_eq!(
        created_pirate.assigned_voice.as_deref(),
        Some("pirate_narrator")
    );
    assert_eq!(
        created_pirate.voice_label.as_deref(),
        Some("Pirate Narrator")
    );
    assert_eq!(
        created_pirate.voice_style_hint.as_deref(),
        Some("Use light nautical phrasing like 'Ahoy!' while keeping updates short and accurate.")
    );

    // 4. Switch peer mid-session to "excited_announcer" and send a dispatch -> wait returns the updated voice + style_hint!
    let switch_resp = client
        .put(format!("{base}/voices/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateVoiceConfigRequest {
            session_voice: Some(SessionVoiceUpdate {
                peer: peer.to_string(),
                voice_id: Some("excited_announcer".to_string()),
            }),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(switch_resp.status(), StatusCode::OK);

    let send_resp = client
        .post(format!("{base}/dispatch/send"))
        .header("sec-fetch-site", "same-origin")
        .json(&DispatchSendRequest {
            peer: peer.to_string(),
            source: SessionSource::Voxloop,
            text: "Check the release status".to_string(),
            device_id: Some("desktop-1".to_string()),
            attachment_ids: Vec::new(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(send_resp.status(), StatusCode::OK);

    let waited: DispatchWaitResponse = client
        .get(format!("{base}/sessions/{peer}/wait?timeout=5"))
        .header(header::AUTHORIZATION, auth)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!waited.timed_out);
    assert_eq!(waited.dispatches.len(), 1);
    assert_eq!(
        waited.assigned_voice.as_deref(),
        Some("excited_announcer")
    );
    assert_eq!(waited.voice_label.as_deref(), Some("Excited Announcer"));
    assert_eq!(
        waited.voice_style_hint.as_deref(),
        Some("Deliver updates with upbeat stadium energy and crisp punchy sentences.")
    );
}

#[tokio::test]
async fn dispatch_config_session_order_persists_sanitizes_and_emits_sse() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, Some("order-secret"), TtsProviderKind::None);
    let state = AppState::from_config(config)
        .unwrap()
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    // 1. GET /dispatch/config initially has empty session_order (omitted when empty)
    let initial_body = client
        .get(format!("{base}/dispatch/config"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        !initial_body.contains("\"session_order\""),
        "empty session_order should be omitted from JSON, got: {initial_body}"
    );
    let initial_cfg: DispatchConfigResponse = serde_json::from_str(&initial_body).unwrap();
    assert!(initial_cfg.session_order.is_empty());

    // Pre-populate default_target, friendly_names_enabled, and session_nicknames
    let seeded: DispatchConfigResponse = client
        .put(format!("{base}/dispatch/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&UpdateDispatchConfigRequest {
            default_target: Some("peer-a".to_string()),
            friendly_names_enabled: Some(true),
            session_nickname: Some(SessionNicknameUpdate {
                peer: "peer-a".to_string(),
                nickname: Some("Nova".to_string()),
            }),
            session_order: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(seeded.default_target.as_deref(), Some("peer-a"));
    assert!(seeded.friendly_names_enabled);
    assert_eq!(
        seeded.session_nicknames.get("peer-a").map(String::as_str),
        Some("Nova")
    );
    assert!(seeded.session_order.is_empty());

    // Connect SSE stream and consume initial QueueSnapshot
    let mut sse_resp = client
        .get(format!("{base}/stream"))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);
    match next_sse_data_event(&mut sse_resp).await {
        StreamEvent::QueueSnapshot { .. } => {}
        other => panic!("expected QueueSnapshot, got: {other:?}"),
    }

    // 2. PUT with ONLY session_order trims, drops empty, deduplicates preserving first occurrence,
    // preserves all other dispatch settings, and emits session_order_updated over SSE
    let updated: DispatchConfigResponse = client
        .put(format!("{base}/dispatch/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&serde_json::json!({
            "session_order": [" peer-b ", "peer-a", "peer-b", "", "   "]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated.session_order, vec!["peer-b", "peer-a"]);
    assert_eq!(updated.default_target.as_deref(), Some("peer-a"));
    assert!(updated.friendly_names_enabled);
    assert_eq!(
        updated.session_nicknames.get("peer-a").map(String::as_str),
        Some("Nova")
    );

    match next_sse_data_event(&mut sse_resp).await {
        StreamEvent::SessionOrderUpdated { session_order } => {
            assert_eq!(session_order, vec!["peer-b", "peer-a"]);
        }
        other => panic!("expected SessionOrderUpdated, got: {other:?}"),
    }

    // Verify persistence on GET /dispatch/config
    let persisted: DispatchConfigResponse = client
        .get(format!("{base}/dispatch/config"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(persisted.session_order, vec!["peer-b", "peer-a"]);
    assert_eq!(persisted.default_target.as_deref(), Some("peer-a"));
    assert!(persisted.friendly_names_enabled);
    assert_eq!(
        persisted.session_nicknames.get("peer-a").map(String::as_str),
        Some("Nova")
    );

    // 3. Cap at 500 entries
    let oversized: Vec<String> = (0..505).map(|i| format!("peer-{i}")).collect();
    let capped: DispatchConfigResponse = client
        .put(format!("{base}/dispatch/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&serde_json::json!({ "session_order": oversized }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(capped.session_order.len(), 500);
    assert_eq!(capped.session_order[0], "peer-0");
    assert_eq!(capped.session_order[499], "peer-499");
    match next_sse_data_event(&mut sse_resp).await {
        StreamEvent::SessionOrderUpdated { session_order } => {
            assert_eq!(session_order.len(), 500);
        }
        other => panic!("expected capped SessionOrderUpdated, got: {other:?}"),
    }

    // 4. PUT with {"session_order": []} clears it cleanly while preserving other settings and emitting SSE
    let cleared: DispatchConfigResponse = client
        .put(format!("{base}/dispatch/config"))
        .header("sec-fetch-site", "same-origin")
        .json(&serde_json::json!({ "session_order": [] }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(cleared.session_order.is_empty());
    assert_eq!(cleared.default_target.as_deref(), Some("peer-a"));
    assert!(cleared.friendly_names_enabled);
    assert_eq!(
        cleared.session_nicknames.get("peer-a").map(String::as_str),
        Some("Nova")
    );

    match next_sse_data_event(&mut sse_resp).await {
        StreamEvent::SessionOrderUpdated { session_order } => {
            assert!(session_order.is_empty());
        }
        other => panic!("expected empty SessionOrderUpdated, got: {other:?}"),
    }

    let after_clear_body = client
        .get(format!("{base}/dispatch/config"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        !after_clear_body.contains("\"session_order\""),
        "cleared session_order should be omitted from JSON, got: {after_clear_body}"
    );
    let after_clear: DispatchConfigResponse = serde_json::from_str(&after_clear_body).unwrap();
    assert!(after_clear.session_order.is_empty());
    assert_eq!(after_clear.default_target.as_deref(), Some("peer-a"));
}

#[tokio::test]
async fn device_version_and_diagnostics() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, None, TtsProviderKind::None);
    let state = AppState::from_config(config).unwrap().with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    // 1. Native Android registers with app_version + version_code.
    let registered: DeviceInfo = client
        .post(format!("{base}/devices/register"))
        .json(&RegisterDeviceRequest {
            device_id: "android-phone-1".to_string(),
            label: "Android Phone".to_string(),
            platform: "android".to_string(),
            app_version: Some("0.3.20".to_string()),
            version_code: Some(50),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(registered.app_version.as_deref(), Some("0.3.20"));
    assert_eq!(registered.version_code, Some(50));

    // 2. WebView sharing the same device_id re-registers with version_code omitted:
    //    existing version_code must be preserved via COALESCE.
    let reregistered: DeviceInfo = client
        .post(format!("{base}/devices/register"))
        .json(&RegisterDeviceRequest {
            device_id: "android-phone-1".to_string(),
            label: "Android Phone".to_string(),
            platform: "android".to_string(),
            app_version: Some("0.3.20".to_string()),
            version_code: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(reregistered.app_version.as_deref(), Some("0.3.20"));
    assert_eq!(reregistered.version_code, Some(50));

    // 3. GET /devices returns the persisted app_version and version_code.
    let devices: Vec<DeviceInfo> = client
        .get(format!("{base}/devices"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let dev = devices
        .iter()
        .find(|d| d.device_id == "android-phone-1")
        .expect("device should be listed");
    assert_eq!(dev.app_version.as_deref(), Some("0.3.20"));
    assert_eq!(dev.version_code, Some(50));

    // 4. POST /devices/{id}/diagnostics accepts valid payloads cleanly (204 No Content).
    let diag_resp = client
        .post(format!("{base}/devices/android-phone-1/diagnostics"))
        .json(&ClientDiagnosticRequest {
            event: "vad_heartbeat".to_string(),
            app_version: Some("0.3.20".to_string()),
            version_code: Some(50),
            fields: serde_json::json!({
                "isRunning": true,
                "phase": "LISTENING",
                "framesRead": 1000,
                "recentPeakRms": 0.042
            }),
        })
        .send()
        .await
        .unwrap();
    assert!(
        diag_resp.status().is_success(),
        "expected 2xx from diagnostics endpoint, got {}",
        diag_resp.status()
    );

    // 5. Oversized fields (> 4096 bytes) are rejected with 413 Payload Too Large.
    let oversized_resp = client
        .post(format!("{base}/devices/android-phone-1/diagnostics"))
        .json(&ClientDiagnosticRequest {
            event: "vad_heartbeat".to_string(),
            app_version: Some("0.3.20".to_string()),
            version_code: Some(50),
            fields: serde_json::json!({ "blob": "x".repeat(5000) }),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(oversized_resp.status(), StatusCode::PAYLOAD_TOO_LARGE);

    // 6. Cross-site browser requests are blocked by check_sec_fetch_site.
    let csrf_resp = client
        .post(format!("{base}/devices/android-phone-1/diagnostics"))
        .header("sec-fetch-site", "cross-site")
        .json(&ClientDiagnosticRequest {
            event: "vad_heartbeat".to_string(),
            app_version: None,
            version_code: None,
            fields: serde_json::json!({}),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(csrf_resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn browser_action_and_open_tv_targeting_sse_and_validation() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, Some("tv-secret"), TtsProviderKind::None);
    let state = AppState::from_config(config)
        .unwrap()
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");
    let auth = "Bearer tv-secret";

    let base_action = |action: &str| BrowserActionRequest {
        action: action.to_string(),
        device: None,
        amount: None,
        zoom_percent: None,
        selector: None,
        text: None,
        dx: None,
        dy: None,
        submit: None,
        picture: None,
        from_peer: Some("agy-tv-test".to_string()),
    };

    // 1. Missing bearer token is rejected with 401
    let unauth = client
        .post(format!("{base}/browser/action"))
        .json(&base_action("reload"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 2. No TV device registered -> 404 for both /browser/action (default "tv") and /open ("tv")
    let no_tv_action = client
        .post(format!("{base}/browser/action"))
        .header(header::AUTHORIZATION, auth)
        .json(&base_action("scroll_down"))
        .send()
        .await
        .unwrap();
    assert_eq!(no_tv_action.status(), StatusCode::NOT_FOUND);

    let no_tv_open = client
        .post(format!("{base}/open"))
        .header(header::AUTHORIZATION, auth)
        .json(&OpenUrlRequest {
            url: "https://example.com/tv".to_string(),
            device: Some("tv".to_string()),
            label: None,
            from_peer: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(no_tv_open.status(), StatusCode::NOT_FOUND);

    // 3. Register a desktop device and multiple named TV devices
    for (id, label, platform) in [
        ("linux-desk-1", "Office Workstation", "linux"),
        ("tv-living-1", "Living Room TV", "TV"),
        ("tv-living-mini", "Living Room TV Mini", "tv"),
        ("tv-bedroom-1", "Bedroom TV", "tv"),
    ] {
        let reg: DeviceInfo = client
            .post(format!("{base}/devices/register"))
            .json(&RegisterDeviceRequest {
                device_id: id.to_string(),
                label: label.to_string(),
                platform: platform.to_string(),
                app_version: Some("0.3.27".to_string()),
                version_code: Some(60),
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(reg.platform, platform.to_ascii_lowercase());
    }

    // Connect SSE stream ONLY for tv-living-1 so live SSE preference beats newer last_seen_at on tv-bedroom-1
    let sse_resp = client
        .get(format!("{base}/stream?device_id=tv-living-1"))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);
    let mut tv_sse = BufferedSseReader::new(sse_resp);
    let (_, snap) = tv_sse.next_named_event().await;
    assert!(matches!(snap, StreamEvent::QueueSnapshot { .. }));

    // 4. POST /open with device="tv" routes to live SSE-connected tv-living-1
    let open_tv: OpenUrlResponse = client
        .post(format!("{base}/open"))
        .header(header::AUTHORIZATION, auth)
        .json(&OpenUrlRequest {
            url: "https://example.com/dashboard".to_string(),
            device: Some("tv".to_string()),
            label: Some("Dashboard".to_string()),
            from_peer: Some("agy-tv-test".to_string()),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(open_tv.ok);
    assert_eq!(open_tv.target_device, "tv-living-1");
    assert!(open_tv.delivered_sse);

    let (open_ev_name, open_ev) = tv_sse.next_named_event().await;
    assert_eq!(open_ev_name.as_deref(), Some("open_url"));
    match open_ev {
        StreamEvent::OpenUrl(ev) => {
            assert_eq!(ev.target_device, "tv-living-1");
            assert_eq!(ev.url, "https://example.com/dashboard");
        }
        other => panic!("expected OpenUrl event, got: {other:?}"),
    }

    // 5. POST /browser/action with default device (omitted) routes to live tv-living-1 and emits event: browser_action
    let mut scroll_req = base_action("scroll_down");
    scroll_req.amount = Some(0.75);
    let scroll_resp: BrowserActionResponse = client
        .post(format!("{base}/browser/action"))
        .header(header::AUTHORIZATION, auth)
        .json(&scroll_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(scroll_resp.ok);
    assert!(scroll_resp.id.starts_with("bact-"));
    assert_eq!(scroll_resp.action, "scroll_down");
    assert_eq!(scroll_resp.target_device, "tv-living-1");
    assert!(scroll_resp.delivered_sse);

    let (ba_name, ba_ev) = tv_sse.next_named_event().await;
    assert_eq!(ba_name.as_deref(), Some("browser_action"));
    match ba_ev {
        StreamEvent::BrowserAction(ev) => {
            assert_eq!(ev.id, scroll_resp.id);
            assert_eq!(ev.action, "scroll_down");
            assert_eq!(ev.target_device, "tv-living-1");
            assert_eq!(ev.amount, Some(0.75));
            assert_eq!(ev.zoom_percent, None);
            assert_eq!(ev.selector, None);
            assert_eq!(ev.text, None);
            assert_eq!(ev.from_peer.as_deref(), Some("agy-tv-test"));
        }
        other => panic!("expected BrowserAction event, got: {other:?}"),
    }

    // 6. Touchpad & keyboard actions (pointer_move, pointer_click, scroll_by, input_text) deliver over SSE
    for (req, expected_action) in [
        (
            BrowserActionRequest {
                dx: Some(0.3),
                dy: Some(-0.2),
                ..base_action("pointer_move")
            },
            "pointer_move",
        ),
        (base_action("pointer_click"), "pointer_click"),
        (
            BrowserActionRequest {
                dy: Some(1.25),
                ..base_action("scroll_by")
            },
            "scroll_by",
        ),
        (
            BrowserActionRequest {
                text: Some("hello tv".to_string()),
                submit: Some(true),
                ..base_action("input_text")
            },
            "input_text",
        ),
        (base_action("display_mode"), "display_mode"),
        (
            BrowserActionRequest {
                text: Some("  TV_RANGE ".to_string()),
                ..base_action("display_mode")
            },
            "display_mode",
        ),
        (
            BrowserActionRequest {
                picture: Some(TvPictureSettings {
                    contrast: 0.90,
                    brightness: -15.0,
                    saturation: 1.05,
                    warmth: 10.0,
                    black_level: 16.0,
                    white_level: 235.0,
                }),
                ..base_action("display_mode")
            },
            "display_mode",
        ),
        (
            BrowserActionRequest {
                text: Some("soft".to_string()),
                picture: TvPictureSettings::for_preset("soft"),
                ..base_action("display_mode")
            },
            "display_mode",
        ),
    ] {
        let expected_picture = req.picture.clone();
        let expected_display_text = if expected_action == "display_mode" {
            match (&req.text, &req.picture) {
                (None, Some(_)) => Some("custom"),
                (None, None) => Some("cycle"),
                (Some(t), _) if t.trim().eq_ignore_ascii_case("soft") => Some("soft"),
                (Some(_), _) => Some("tv_range"),
            }
        } else {
            None
        };
        let resp: BrowserActionResponse = client
            .post(format!("{base}/browser/action"))
            .header(header::AUTHORIZATION, auth)
            .json(&req)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(resp.ok);
        assert_eq!(resp.action, expected_action);
        assert_eq!(resp.target_device, "tv-living-1");
        assert!(resp.delivered_sse);

        let (ev_name, ev) = tv_sse.next_named_event().await;
        assert_eq!(ev_name.as_deref(), Some("browser_action"));
        match ev {
            StreamEvent::BrowserAction(ba) => {
                assert_eq!(ba.action, expected_action);
                if expected_action == "input_text" {
                    assert_eq!(ba.text.as_deref(), Some("hello tv"));
                    assert_eq!(ba.submit, Some(true));
                }
                if let Some(expected_mode) = expected_display_text {
                    assert_eq!(ba.text.as_deref(), Some(expected_mode));
                    assert_eq!(ba.picture, expected_picture);
                }
            }
            other => panic!("expected BrowserAction event, got: {other:?}"),
        }
    }

    // 7. Custom name targeting (exact case-insensitive match before substring, on BOTH /open and /browser/action)
    let by_substring_open: OpenUrlResponse = client
        .post(format!("{base}/open"))
        .header(header::AUTHORIZATION, auth)
        .json(&OpenUrlRequest {
            url: "https://example.com/bedroom".to_string(),
            device: Some("bedroom".to_string()),
            label: None,
            from_peer: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(by_substring_open.target_device, "tv-bedroom-1");
    assert!(!by_substring_open.delivered_sse);

    let by_exact_name: BrowserActionResponse = client
        .post(format!("{base}/browser/action"))
        .header(header::AUTHORIZATION, auth)
        .json(&BrowserActionRequest {
            device: Some("living room tv".to_string()),
            ..base_action("reload")
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(by_exact_name.target_device, "tv-living-1");
    assert!(by_exact_name.delivered_sse);

    let by_mini_substring: BrowserActionResponse = client
        .post(format!("{base}/browser/action"))
        .header(header::AUTHORIZATION, auth)
        .json(&BrowserActionRequest {
            device: Some("mini".to_string()),
            ..base_action("home")
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(by_mini_substring.target_device, "tv-living-mini");
    assert!(!by_mini_substring.delivered_sse);

    let by_exact_id: BrowserActionResponse = client
        .post(format!("{base}/browser/action"))
        .header(header::AUTHORIZATION, auth)
        .json(&BrowserActionRequest {
            device: Some("tv-bedroom-1".to_string()),
            ..base_action("back")
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(by_exact_id.target_device, "tv-bedroom-1");
    assert!(!by_exact_id.delivered_sse);

    // Unknown device name on /browser/action -> 404
    let unknown_dev = client
        .post(format!("{base}/browser/action"))
        .header(header::AUTHORIZATION, auth)
        .json(&BrowserActionRequest {
            device: Some("Kitchen".to_string()),
            ..base_action("reload")
        })
        .send()
        .await
        .unwrap();
    assert_eq!(unknown_dev.status(), StatusCode::NOT_FOUND);

    // 8. Validation rejections (all 400 Bad Request)
    let invalid_requests = [
        base_action("unknown_action"),
        base_action("zoom_set"),
        BrowserActionRequest {
            zoom_percent: Some(40),
            ..base_action("zoom_set")
        },
        BrowserActionRequest {
            zoom_percent: Some(350),
            ..base_action("zoom_set")
        },
        BrowserActionRequest {
            amount: Some(0.01),
            ..base_action("scroll_down")
        },
        BrowserActionRequest {
            amount: Some(6.0),
            ..base_action("scroll_up")
        },
        base_action("click"),
        BrowserActionRequest {
            text: Some("   ".to_string()),
            selector: Some("".to_string()),
            ..base_action("click")
        },
        base_action("pointer_move"),
        BrowserActionRequest {
            dx: Some(2.5),
            ..base_action("pointer_move")
        },
        base_action("scroll_by"),
        BrowserActionRequest {
            dy: Some(-5.5),
            ..base_action("scroll_by")
        },
        base_action("input_text"),
        BrowserActionRequest {
            text: Some("   ".to_string()),
            ..base_action("input_text")
        },
        BrowserActionRequest {
            text: Some("hdr".to_string()),
            ..base_action("display_mode")
        },
        BrowserActionRequest {
            text: Some("tv-range".to_string()),
            ..base_action("display_mode")
        },
        BrowserActionRequest {
            text: Some("custom".to_string()),
            ..base_action("display_mode")
        },
        BrowserActionRequest {
            text: Some("cycle".to_string()),
            picture: Some(TvPictureSettings::default()),
            ..base_action("display_mode")
        },
        BrowserActionRequest {
            picture: Some(TvPictureSettings {
                contrast: 2.0,
                ..TvPictureSettings::default()
            }),
            ..base_action("display_mode")
        },
        BrowserActionRequest {
            picture: Some(TvPictureSettings {
                white_level: 150.0,
                ..TvPictureSettings::default()
            }),
            ..base_action("display_mode")
        },
    ];
    for bad in invalid_requests {
        let resp = client
            .post(format!("{base}/browser/action"))
            .header(header::AUTHORIZATION, auth)
            .json(&bad)
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "expected 400 for invalid browser action {bad:?}"
        );
    }
}

#[tokio::test]
async fn window_action_sse_round_trip_timeout_offline_and_validation() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, Some("win-secret"), TtsProviderKind::None);
    let state = AppState::from_config(config)
        .unwrap()
        .with_agent_bus_enabled(false);
    let app = build_router(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");
    let auth = "Bearer win-secret";

    let base_req = |action: &str| WindowActionRequest {
        action: action.to_string(),
        device: None,
        query: None,
        from_peer: Some("agy-window-test".to_string()),
        wait_ms: Some(2000),
    };

    // 1. Missing bearer token (without trusted UI headers) -> 401
    let unauth = client
        .post(format!("{base}/desktop/window"))
        .json(&base_req("list"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 2. No Linux desktop device registered -> 404 (even with trusted desktop Origin)
    let no_linux = client
        .post(format!("{base}/desktop/window"))
        .header(header::ORIGIN, "tauri://localhost")
        .json(&base_req("list"))
        .send()
        .await
        .unwrap();
    assert_eq!(no_linux.status(), StatusCode::NOT_FOUND);

    // 3. Register two Linux desktops: one live SSE-connected, one offline
    for (id, label) in [
        ("linux-desk-1", "Main Workstation"),
        ("linux-desk-offline", "Backup Desktop"),
    ] {
        let reg = client
            .post(format!("{base}/devices/register"))
            .json(&RegisterDeviceRequest {
                device_id: id.to_string(),
                label: label.to_string(),
                platform: "linux".to_string(),
                app_version: Some("0.4.0".to_string()),
                version_code: Some(70),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(reg.status(), StatusCode::OK);
    }

    let sse_resp = client
        .get(format!("{base}/stream?device_id=linux-desk-1"))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);
    let mut desk_sse = BufferedSseReader::new(sse_resp);
    let (_, snap) = desk_sse.next_named_event().await;
    assert!(matches!(snap, StreamEvent::QueueSnapshot { .. }));

    // 4. Synchronous round-trip: POST /desktop/window (list, default device="linux") -> SSE event: window_action
    //    -> desktop WebView posts POST /desktop/window/result -> synchronous WindowActionResponse with windows list
    let list_client = client.clone();
    let list_url = format!("{base}/desktop/window");
    let list_handle = tokio::spawn(async move {
        list_client
            .post(&list_url)
            .header(header::AUTHORIZATION, auth)
            .json(&base_req("list"))
            .send()
            .await
            .unwrap()
            .json::<WindowActionResponse>()
            .await
            .unwrap()
    });

    let (ev_name, ev) = desk_sse.next_named_event().await;
    assert_eq!(ev_name.as_deref(), Some("window_action"));
    let action_id = match ev {
        StreamEvent::WindowAction(wa) => {
            assert!(wa.id.starts_with("wact-"));
            assert_eq!(wa.action, "list");
            assert_eq!(wa.target_device, "linux-desk-1");
            assert_eq!(wa.query, None);
            assert_eq!(wa.from_peer.as_deref(), Some("agy-window-test"));
            wa.id
        }
        other => panic!("expected WindowAction event, got: {other:?}"),
    };

    let sample_windows = vec![
        DesktopWindowInfo {
            id: "{win-1}".to_string(),
            title: "Firefox".to_string(),
            app: "firefox".to_string(),
            active: true,
            minimized: false,
            maximized: true,
        },
        DesktopWindowInfo {
            id: "{win-2}".to_string(),
            title: "Konsole".to_string(),
            app: "konsole".to_string(),
            active: false,
            minimized: true,
            maximized: false,
        },
    ];

    // Desktop WebView posts result using trusted desktop Origin (no Bearer token needed)
    let result_post = client
        .post(format!("{base}/desktop/window/result"))
        .header(header::ORIGIN, "tauri://localhost")
        .json(&WindowActionResult {
            id: action_id.clone(),
            ok: true,
            message: "Listed 2 window(s)".to_string(),
            windows: Some(sample_windows.clone()),
            monitors: None,
            attachment_id: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(result_post.status(), StatusCode::OK);
    let result_body: Value = result_post.json().await.unwrap();
    assert_eq!(result_body["ok"], true);

    let list_resp = list_handle.await.unwrap();
    assert!(list_resp.ok);
    assert_eq!(list_resp.id, action_id);
    assert_eq!(list_resp.action, "list");
    assert_eq!(list_resp.target_device, "linux-desk-1");
    assert!(list_resp.delivered_sse);
    assert!(!list_resp.timed_out);
    assert_eq!(list_resp.message, "Listed 2 window(s)");
    assert_eq!(list_resp.windows, Some(sample_windows));
    assert_eq!(list_resp.attachment_id, None);
    assert!(
        state.pending_window_actions.lock().unwrap().is_empty(),
        "pending_window_actions should be empty after completion"
    );

    // 4a. list_monitors round-trip: propagates monitors list from WindowActionResult to WindowActionResponse
    let mon_client = client.clone();
    let mon_url = format!("{base}/desktop/window");
    let mon_handle = tokio::spawn(async move {
        mon_client
            .post(&mon_url)
            .header(header::AUTHORIZATION, auth)
            .json(&WindowActionRequest {
                action: "list_monitors".to_string(),
                device: None,
                query: Some("ignored".to_string()),
                from_peer: Some("agy-window-test".to_string()),
                wait_ms: None,
            })
            .send()
            .await
            .unwrap()
            .json::<WindowActionResponse>()
            .await
            .unwrap()
    });

    let (ev_name, ev) = desk_sse.next_named_event().await;
    assert_eq!(ev_name.as_deref(), Some("window_action"));
    let mon_id = match ev {
        StreamEvent::WindowAction(wa) => {
            assert_eq!(wa.action, "list_monitors");
            assert_eq!(wa.query, None);
            assert_eq!(wa.target_device, "linux-desk-1");
            wa.id
        }
        other => panic!("expected WindowAction event, got: {other:?}"),
    };

    let sample_monitors = vec![
        DesktopMonitorInfo {
            name: "DP-1".to_string(),
            model: "Dell U2723QE".to_string(),
            x: 0,
            y: 0,
            width: 3840,
            height: 2160,
            scale: 1.5,
            portrait: false,
            active: true,
        },
        DesktopMonitorInfo {
            name: "DP-2".to_string(),
            model: "LG 27UP850".to_string(),
            x: 3840,
            y: 0,
            width: 2160,
            height: 3840,
            scale: 1.25,
            portrait: true,
            active: false,
        },
    ];

    let mon_res_post = client
        .post(format!("{base}/desktop/window/result"))
        .header(header::ORIGIN, "tauri://localhost")
        .json(&WindowActionResult {
            id: mon_id.clone(),
            ok: true,
            message: "Listed 2 monitor(s)".to_string(),
            windows: None,
            monitors: Some(sample_monitors.clone()),
            attachment_id: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(mon_res_post.status(), StatusCode::OK);

    let mon_resp = mon_handle.await.unwrap();
    assert!(mon_resp.ok);
    assert_eq!(mon_resp.id, mon_id);
    assert_eq!(mon_resp.action, "list_monitors");
    assert_eq!(mon_resp.monitors, Some(sample_monitors));
    assert_eq!(mon_resp.windows, None);
    assert!(state.pending_window_actions.lock().unwrap().is_empty());

    // 4b. Screenshot round-trip: optional query passes through trimmed, wait_ms defaults to 10s,
    //     and attachment_id propagates from WindowActionResult to WindowActionResponse
    let shot_client = client.clone();
    let shot_url = format!("{base}/desktop/window");
    let shot_handle = tokio::spawn(async move {
        shot_client
            .post(&shot_url)
            .header(header::AUTHORIZATION, auth)
            .json(&WindowActionRequest {
                action: "screenshot".to_string(),
                device: None,
                query: Some("  active  ".to_string()),
                from_peer: Some("agy-window-test".to_string()),
                wait_ms: None,
            })
            .send()
            .await
            .unwrap()
            .json::<WindowActionResponse>()
            .await
            .unwrap()
    });

    let (ev_name, ev) = desk_sse.next_named_event().await;
    assert_eq!(ev_name.as_deref(), Some("window_action"));
    let shot_id = match ev {
        StreamEvent::WindowAction(wa) => {
            assert_eq!(wa.action, "screenshot");
            assert_eq!(wa.query.as_deref(), Some("active"));
            assert_eq!(wa.target_device, "linux-desk-1");
            wa.id
        }
        other => panic!("expected WindowAction event, got: {other:?}"),
    };

    let shot_res_post = client
        .post(format!("{base}/desktop/window/result"))
        .header(header::ORIGIN, "tauri://localhost")
        .json(&WindowActionResult {
            id: shot_id.clone(),
            ok: true,
            message: "Captured active window screenshot".to_string(),
            windows: None,
            monitors: None,
            attachment_id: Some("att-01SHOT999".to_string()),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(shot_res_post.status(), StatusCode::OK);

    let shot_resp = shot_handle.await.unwrap();
    assert!(shot_resp.ok);
    assert_eq!(shot_resp.id, shot_id);
    assert_eq!(shot_resp.action, "screenshot");
    assert_eq!(shot_resp.target_device, "linux-desk-1");
    assert!(shot_resp.delivered_sse);
    assert!(!shot_resp.timed_out);
    assert_eq!(shot_resp.message, "Captured active window screenshot");
    assert_eq!(shot_resp.windows, None);
    assert_eq!(shot_resp.attachment_id.as_deref(), Some("att-01SHOT999"));
    assert!(state.pending_window_actions.lock().unwrap().is_empty());

    // 5. Desktop failure propagation (e.g., focus query with no matching window)
    let focus_client = client.clone();
    let focus_url = format!("{base}/desktop/window");
    let focus_handle = tokio::spawn(async move {
        focus_client
            .post(&focus_url)
            .header(header::AUTHORIZATION, auth)
            .json(&WindowActionRequest {
                action: "focus".to_string(),
                device: Some("Main Workstation".to_string()),
                query: Some("  nonexistent  ".to_string()),
                from_peer: Some("agy-window-test".to_string()),
                wait_ms: Some(2000),
            })
            .send()
            .await
            .unwrap()
            .json::<WindowActionResponse>()
            .await
            .unwrap()
    });

    let (ev_name, ev) = desk_sse.next_named_event().await;
    assert_eq!(ev_name.as_deref(), Some("window_action"));
    let focus_id = match ev {
        StreamEvent::WindowAction(wa) => {
            assert_eq!(wa.action, "focus");
            assert_eq!(wa.query.as_deref(), Some("nonexistent"));
            assert_eq!(wa.target_device, "linux-desk-1");
            wa.id
        }
        other => panic!("expected WindowAction event, got: {other:?}"),
    };

    let focus_res_post = client
        .post(format!("{base}/desktop/window/result"))
        .header("sec-fetch-site", "same-origin")
        .json(&WindowActionResult {
            id: focus_id.clone(),
            ok: false,
            message: "No open window matching 'nonexistent'".to_string(),
            windows: None,
            monitors: None,
            attachment_id: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(focus_res_post.status(), StatusCode::OK);

    let focus_resp = focus_handle.await.unwrap();
    assert!(!focus_resp.ok);
    assert_eq!(focus_resp.id, focus_id);
    assert!(focus_resp.delivered_sse);
    assert!(!focus_resp.timed_out);
    assert_eq!(focus_resp.message, "No open window matching 'nonexistent'");
    assert_eq!(focus_resp.windows, None);
    assert!(state.pending_window_actions.lock().unwrap().is_empty());

    // 6. Timeout when desktop does not respond within wait_ms (clamped >= 500ms) cleans up map
    let timeout_resp: WindowActionResponse = client
        .post(format!("{base}/desktop/window"))
        .header(header::AUTHORIZATION, auth)
        .json(&WindowActionRequest {
            action: "minimize_all".to_string(),
            device: None,
            query: None,
            from_peer: None,
            wait_ms: Some(500),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!timeout_resp.ok);
    assert!(timeout_resp.delivered_sse);
    assert!(timeout_resp.timed_out);
    assert_eq!(timeout_resp.message, "Desktop did not respond in time");
    assert_eq!(timeout_resp.windows, None);
    assert!(
        state.pending_window_actions.lock().unwrap().is_empty(),
        "pending_window_actions must be cleaned up after timeout"
    );

    // Drain the SSE event emitted for the timed-out action
    let (ev_name, _) = desk_sse.next_named_event().await;
    assert_eq!(ev_name.as_deref(), Some("window_action"));

    // 7. Offline desktop target returns immediately with delivered_sse = false
    let offline_resp: WindowActionResponse = client
        .post(format!("{base}/desktop/window"))
        .header(header::AUTHORIZATION, auth)
        .json(&WindowActionRequest {
            action: "restore_all".to_string(),
            device: Some("linux-desk-offline".to_string()),
            query: None,
            from_peer: None,
            wait_ms: Some(5000),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!offline_resp.ok);
    assert_eq!(offline_resp.target_device, "linux-desk-offline");
    assert!(!offline_resp.delivered_sse);
    assert!(!offline_resp.timed_out);
    assert!(state.pending_window_actions.lock().unwrap().is_empty());

    // 8. Validation rejections (400 Bad Request) and CSRF block (403 Forbidden) on result endpoint
    let invalid_requests = [
        base_req("unsupported_action"),
        base_req("focus"),
        WindowActionRequest {
            query: Some("   ".to_string()),
            ..base_req("minimize")
        },
        base_req("maximize"),
        base_req("close"),
        base_req("launch"),
        WindowActionRequest {
            query: Some("bad\ncontrol".to_string()),
            ..base_req("focus")
        },
        WindowActionRequest {
            query: Some("x".repeat(300)),
            ..base_req("focus")
        },
    ];
    for bad in invalid_requests {
        let resp = client
            .post(format!("{base}/desktop/window"))
            .header(header::AUTHORIZATION, auth)
            .json(&bad)
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "expected 400 for invalid window action {bad:?}"
        );
    }

    let empty_result_id = client
        .post(format!("{base}/desktop/window/result"))
        .json(&WindowActionResult {
            id: "   ".to_string(),
            ok: true,
            message: "ok".to_string(),
            windows: None,
            monitors: None,
            attachment_id: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(empty_result_id.status(), StatusCode::BAD_REQUEST);

    let csrf_result = client
        .post(format!("{base}/desktop/window/result"))
        .header("sec-fetch-site", "cross-site")
        .json(&WindowActionResult {
            id: "wact-01CSRF".to_string(),
            ok: true,
            message: "ok".to_string(),
            windows: None,
            monitors: None,
            attachment_id: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(csrf_result.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn remote_openai_compat_stt_sends_session_and_dictionary_prompt_and_falls_back_on_error() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use voxloop_server::stt::openai_compat::OpenAiCompatStt;
    use voxloop_server::stt::parakeet::ParakeetOrtEngine;

    let fail_remote = Arc::new(AtomicBool::new(false));
    let seen_prompt: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let seen_auth: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    let fail_clone = Arc::clone(&fail_remote);
    let prompt_clone = Arc::clone(&seen_prompt);
    let auth_clone = Arc::clone(&seen_auth);

    let mock_stt_app = Router::new().route(
        "/v1/audio/transcriptions",
        post(move |headers: HeaderMap, mut multipart: axum::extract::Multipart| {
            let fail = Arc::clone(&fail_clone);
            let prompt_slot = Arc::clone(&prompt_clone);
            let auth_slot = Arc::clone(&auth_clone);
            async move {
                if fail.load(Ordering::SeqCst) {
                    return (
                        StatusCode::SERVICE_UNAVAILABLE,
                        Json(json!({ "error": "temporary overload" })),
                    );
                }

                *auth_slot.lock().unwrap() = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);

                while let Ok(Some(field)) = multipart.next_field().await {
                    if field.name() == Some("prompt") {
                        *prompt_slot.lock().unwrap() = field.text().await.ok();
                    } else {
                        let _ = field.bytes().await;
                    }
                }

                (
                    StatusCode::OK,
                    Json(json!({
                        "text": "Um, ask Atlas to deploy NebulaDB on tail scale.",
                        "language": "en",
                        "inference_ms": 64
                    })),
                )
            }
        }),
    );

    let mock_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_addr = mock_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(mock_listener, mock_stt_app).await.unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let mut config = test_config(&tmp, None, TtsProviderKind::None);
    config.stt_base_url = Some(format!("http://{mock_addr}"));
    config.stt_api_key = Some("stt-secret-token".to_string());
    config.stt_model = "whisper-large-v3-turbo".to_string();

    let store = Store::open(&config.db_path(), &config.audio_dir()).unwrap();
    let push = WebPushManager::load_or_generate(&store, config.vapid_subject.clone()).unwrap();

    // Seed an active session and a custom dictionary entry so prompt biasing picks them up.
    store
        .upsert_session(&RegisterSessionRequest {
            peer: "agy-demo-c658".to_string(),
            harness: HarnessKind::Claude,
            host: "dev-box".to_string(),
            project: "NebulaProject".to_string(),
            title: Some("Release Manager".to_string()),
            nickname: Some("Atlas".to_string()),
            listening: true,
        })
        .unwrap();

    let remote = OpenAiCompatStt::new(
        format!("http://{mock_addr}"),
        config.stt_model.clone(),
        config.stt_api_key.clone(),
        Duration::from_secs(5),
    );
    let stt = Arc::new(SttService::with_parts(
        Some(remote),
        ParakeetOrtEngine::with_mock_transcript("fallback parakeet transcript"),
    ));
    let state = AppState::with_components(config, store, None, stt, push)
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let base = format!("http://{addr}{API_PREFIX}");
    let client = reqwest::Client::new();

    // 1. /config reports the configured remote STT model name.
    let cfg_info: ServerConfigInfo = client
        .get(format!("{base}/config"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cfg_info.stt_engine, "whisper-large-v3-turbo");

    // 2. Add a custom dictionary entry so it is included in both prompt biasing and post-rewrite.
    let dict_resp = client
        .put(format!("{base}/dictionary"))
        .json(&UpdateDictionaryRequest {
            enabled: Some(true),
            use_builtin_dev_terms: Some(true),
            entries: Some(vec![DictionaryEntry {
                from: "nebula db".to_string(),
                to: "NebulaDB".to_string(),
                enabled: true,
            }]),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(dict_resp.status(), StatusCode::OK);

    // 3. POST /transcribe forwards WAV + prompt + Bearer auth to remote STT and applies post-processing.
    let wav = make_tone_wav_16k(8_000);
    let form = reqwest::multipart::Form::new().part(
        "audio",
        reqwest::multipart::Part::bytes(wav.clone())
            .file_name("clip.wav")
            .mime_str("audio/wav")
            .unwrap(),
    );
    let out: TranscribeResponse = client
        .post(format!("{base}/transcribe?strip_fillers=true"))
        .multipart(form)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(
        out.raw_text.as_deref(),
        Some("Um, ask Atlas to deploy NebulaDB on tail scale.")
    );
    assert_eq!(out.text, "Ask Atlas to deploy NebulaDB on Tailscale.");
    assert_eq!(out.language.as_deref(), Some("en"));
    assert_eq!(out.inference_ms, 64);

    assert_eq!(
        seen_auth.lock().unwrap().as_deref(),
        Some("Bearer stt-secret-token")
    );
    let prompt = seen_prompt
        .lock()
        .unwrap()
        .clone()
        .expect("remote STT should receive prompt bias");
    assert!(prompt.contains("Atlas"), "missing session nickname in {prompt}");
    assert!(
        prompt.contains("Release Manager"),
        "missing session title in {prompt}"
    );
    assert!(
        prompt.contains("NebulaProject"),
        "missing session project in {prompt}"
    );
    assert!(
        prompt.contains("NebulaDB"),
        "missing user dictionary term in {prompt}"
    );
    assert!(
        prompt.contains("Tailscale"),
        "missing built-in dev term in {prompt}"
    );
    assert!(
        !prompt.contains("agy-demo-c658"),
        "bare session ID should be excluded from {prompt}"
    );

    // 4. When remote STT fails with 503, POST /transcribe falls back cleanly to local Parakeet.
    fail_remote.store(true, Ordering::SeqCst);
    let fallback_form = reqwest::multipart::Form::new().part(
        "audio",
        reqwest::multipart::Part::bytes(wav)
            .file_name("clip.wav")
            .mime_str("audio/wav")
            .unwrap(),
    );
    let fallback_out: TranscribeResponse = client
        .post(format!("{base}/transcribe"))
        .multipart(fallback_form)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(fallback_out.text, "fallback parakeet transcript");
}

#[test]
fn short_clip_speaker_grace_allows_only_pure_chat_switches() {
    use chrono::Utc;
    use voxloop_core::{HarnessKind, RoutableSession, SessionSource};
    use voxloop_server::routes::should_allow_short_clip_chat_switch_grace;

    let now = Utc::now();
    let sessions = vec![
        RoutableSession {
            id: "voxloop:agy-voxloop-1".to_string(),
            peer: "agy-voxloop-1".to_string(),
            harness: HarnessKind::Agy,
            host: "dev-box".to_string(),
            project: "voxloop".to_string(),
            title: Some("VoxLoop".to_string()),
            nickname: Some("VoxLoop".to_string()),
            source: SessionSource::Voxloop,
            listening: true,
            last_seen_at: now,
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        },
        RoutableSession {
            id: "voxloop:claude-threejs-2".to_string(),
            peer: "claude-threejs-2".to_string(),
            harness: HarnessKind::Claude,
            host: "dev-box".to_string(),
            project: "three-js".to_string(),
            title: Some("Three.js".to_string()),
            nickname: Some("Alpha".to_string()),
            source: SessionSource::Voxloop,
            listening: true,
            last_seen_at: now,
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        },
    ];

    // 1. Short bare session switches and explicit switch commands within grace margin are allowed.
    assert!(should_allow_short_clip_chat_switch_grace(
        1_100,
        0.45,
        0.52,
        "VoxLoop",
        &sessions,
        now,
    ));
    assert!(should_allow_short_clip_chat_switch_grace(
        1_100,
        0.45,
        0.52,
        "Switch, chat, VoxLoop",
        &sessions,
        now,
    ));
    assert!(should_allow_short_clip_chat_switch_grace(
        1_250,
        0.41,
        0.52,
        "Open, chat: Three.js",
        &sessions,
        now,
    ));
    assert!(should_allow_short_clip_chat_switch_grace(
        1_000,
        0.44,
        0.52,
        "Alpha.",
        &sessions,
        now,
    ));

    // 2. Normal agent instructions and messages with a body are STILL strictly rejected.
    assert!(!should_allow_short_clip_chat_switch_grace(
        1_500,
        0.45,
        0.52,
        "Deploy now",
        &sessions,
        now,
    ));
    assert!(!should_allow_short_clip_chat_switch_grace(
        1_500,
        0.45,
        0.52,
        "VoxLoop, deploy now",
        &sessions,
        now,
    ));
    assert!(!should_allow_short_clip_chat_switch_grace(
        1_500,
        0.45,
        0.52,
        "Switch chat Alpha. Tell him to deploy now.",
        &sessions,
        now,
    ));
    assert!(!should_allow_short_clip_chat_switch_grace(
        1_500,
        0.45,
        0.52,
        "Please switch the branch to main",
        &sessions,
        now,
    ));
    assert!(!should_allow_short_clip_chat_switch_grace(
        1_100,
        0.45,
        0.52,
        "UnmatchedSessionName",
        &sessions,
        now,
    ));

    // 3. Very low scores (stranger / background noise) are STILL strictly rejected even for "VoxLoop".
    assert!(!should_allow_short_clip_chat_switch_grace(
        1_100,
        0.25,
        0.52,
        "VoxLoop",
        &sessions,
        now,
    ));
    assert!(!should_allow_short_clip_chat_switch_grace(
        1_100,
        0.25,
        0.52,
        "Switch, chat, VoxLoop",
        &sessions,
        now,
    ));
    assert!(!should_allow_short_clip_chat_switch_grace(
        1_100,
        0.37,
        0.52,
        "VoxLoop",
        &sessions,
        now,
    ));
    // Floor at 0.32 protects even when threshold is low (e.g. 0.40 -> 0.40 - 0.14 = 0.26, clamped to 0.32).
    assert!(!should_allow_short_clip_chat_switch_grace(
        1_100,
        0.31,
        0.40,
        "VoxLoop",
        &sessions,
        now,
    ));

    // 4. Clips longer than 2,200 ms are STILL strictly rejected.
    assert!(!should_allow_short_clip_chat_switch_grace(
        2_300,
        0.45,
        0.52,
        "VoxLoop",
        &sessions,
        now,
    ));
}

#[tokio::test]
async fn window_action_screenshot_persists_silent_thread_message_and_broadcasts() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, Some("shot-secret"), TtsProviderKind::None);
    let state = AppState::from_config(config)
        .unwrap()
        .with_agent_bus_enabled(false);
    let app = build_router(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");
    let auth = "Bearer shot-secret";

    // Register Linux desktop + connect live SSE stream.
    let reg_dev = client
        .post(format!("{base}/devices/register"))
        .json(&RegisterDeviceRequest {
            device_id: "linux-desk-shot".to_string(),
            label: "Desktop Workstation".to_string(),
            platform: "linux".to_string(),
            app_version: Some("0.4.0".to_string()),
            version_code: Some(71),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(reg_dev.status(), StatusCode::OK);

    let sse_resp = client
        .get(format!("{base}/stream?device_id=linux-desk-shot"))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);
    let mut sse = BufferedSseReader::new(sse_resp);
    let (_, snap) = sse.next_named_event().await;
    assert!(matches!(snap, StreamEvent::QueueSnapshot { .. }));

    // Register an agent session with metadata and nickname so screenshot inherits it.
    let reg_sess = client
        .post(format!("{base}/sessions/register"))
        .header(header::AUTHORIZATION, auth)
        .json(&RegisterSessionRequest {
            peer: "agent-shot-peer".to_string(),
            harness: HarnessKind::Claude,
            host: "dev-box".to_string(),
            project: "demo-app".to_string(),
            title: Some("UI Polish".to_string()),
            nickname: Some("Nova".to_string()),
            listening: true,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(reg_sess.status(), StatusCode::OK);

    // Upload a real PNG attachment to reference from the screenshot result.
    let png = minimal_png_bytes(120, 80);
    let upload_resp = client
        .post(format!("{base}/attachments"))
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "image/png")
        .header("x-filename", "desktop-capture.png")
        .body(png.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(upload_resp.status(), StatusCode::CREATED);
    let uploaded: UploadAttachmentResponse = upload_resp.json().await.unwrap();

    // 1. Successful screenshot with attachment_id + registered from_peer creates a silent Dismissed Notify message.
    let c1 = client.clone();
    let url = format!("{base}/desktop/window");
    let shot_handle = tokio::spawn(async move {
        c1.post(&url)
            .header(header::AUTHORIZATION, auth)
            .json(&WindowActionRequest {
                action: "screenshot".to_string(),
                device: None,
                query: Some("active".to_string()),
                from_peer: Some("agent-shot-peer".to_string()),
                wait_ms: Some(3000),
            })
            .send()
            .await
            .unwrap()
            .json::<WindowActionResponse>()
            .await
            .unwrap()
    });

    let (ev_name, ev) = sse.next_named_event().await;
    assert_eq!(ev_name.as_deref(), Some("window_action"));
    let shot_id = match ev {
        StreamEvent::WindowAction(wa) => wa.id,
        other => panic!("expected WindowAction, got {other:?}"),
    };

    let post_res = client
        .post(format!("{base}/desktop/window/result"))
        .header(header::ORIGIN, "tauri://localhost")
        .json(&WindowActionResult {
            id: shot_id.clone(),
            ok: true,
            message: "  Captured active window (120x80)  ".to_string(),
            windows: None,
            monitors: None,
            attachment_id: Some(uploaded.id.clone()),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(post_res.status(), StatusCode::OK);

    let shot_resp = shot_handle.await.unwrap();
    assert!(shot_resp.ok);
    assert_eq!(shot_resp.attachment_id.as_deref(), Some(uploaded.id.as_str()));

    // Verify SSE broadcast emitted MessageCreated with unread_count == 0 and the attachment.
    let (created_ev_name, created_ev) = sse.next_named_event().await;
    assert_eq!(created_ev_name, None);
    let broadcast_msg = match created_ev {
        StreamEvent::MessageCreated {
            message,
            unread_count,
        } => {
            assert_eq!(unread_count, 0);
            message
        }
        other => panic!("expected MessageCreated, got {other:?}"),
    };
    assert!(broadcast_msg.id.starts_with("msg-"));
    assert_eq!(broadcast_msg.mode, MessageMode::Notify);
    assert_eq!(broadcast_msg.status, MessageStatus::Dismissed);
    assert_eq!(broadcast_msg.agent_peer, "agent-shot-peer");
    assert_eq!(broadcast_msg.harness, HarnessKind::Claude);
    assert_eq!(broadcast_msg.host, "dev-box");
    assert_eq!(broadcast_msg.project, "demo-app");
    assert_eq!(broadcast_msg.session_title.as_deref(), Some("UI Polish"));
    assert_eq!(broadcast_msg.sender_nickname.as_deref(), Some("Nova"));
    assert_eq!(broadcast_msg.spoken_text, "Captured active window (120x80)");
    assert_eq!(broadcast_msg.voice_id, "");
    assert_eq!(broadcast_msg.audio_hash, None);
    assert_eq!(broadcast_msg.audio_url, None);
    assert_eq!(broadcast_msg.duration_ms, None);
    assert_eq!(broadcast_msg.intro_audio_url, None);
    assert_eq!(broadcast_msg.intro_duration_ms, None);
    assert!(broadcast_msg.replied_at.is_some());
    assert_eq!(broadcast_msg.attachments.len(), 1);
    assert_eq!(broadcast_msg.attachments[0].id, uploaded.id);
    assert_eq!(broadcast_msg.attachments[0].url, uploaded.url);
    assert_eq!(broadcast_msg.attachments[0].mime, "image/png");
    assert_eq!(broadcast_msg.attachments[0].width, Some(120));
    assert_eq!(broadcast_msg.attachments[0].height, Some(80));
    assert_eq!(broadcast_msg.attachments[0].bytes, png.len() as u64);
    assert_eq!(
        broadcast_msg.attachments[0].filename.as_deref(),
        Some("desktop-capture.png")
    );

    // Verify unread count remains 0 and message is persisted in GET /messages.
    assert_eq!(state.store.count_waiting().unwrap(), 0);
    let listed: Vec<VoiceMessage> = client
        .get(format!("{base}/messages"))
        .header(header::AUTHORIZATION, auth)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, broadcast_msg.id);
    assert_eq!(listed[0].attachments, broadcast_msg.attachments);

    // 2. Unregistered peer + blank result message falls back cleanly to HarnessKind::Other and "Captured screenshot".
    let c2 = client.clone();
    let url2 = format!("{base}/desktop/window");
    let shot2_handle = tokio::spawn(async move {
        c2.post(&url2)
            .header(header::AUTHORIZATION, auth)
            .json(&WindowActionRequest {
                action: "screenshot".to_string(),
                device: None,
                query: None,
                from_peer: Some("unregistered-peer".to_string()),
                wait_ms: Some(3000),
            })
            .send()
            .await
            .unwrap()
            .json::<WindowActionResponse>()
            .await
            .unwrap()
    });
    let (_, ev2) = sse.next_named_event().await;
    let shot2_id = match ev2 {
        StreamEvent::WindowAction(wa) => wa.id,
        other => panic!("expected WindowAction, got {other:?}"),
    };
    client
        .post(format!("{base}/desktop/window/result"))
        .header(header::ORIGIN, "tauri://localhost")
        .json(&WindowActionResult {
            id: shot2_id,
            ok: true,
            message: "   ".to_string(),
            windows: None,
            monitors: None,
            attachment_id: Some(uploaded.id.clone()),
        })
        .send()
        .await
        .unwrap();
    let shot2_resp = shot2_handle.await.unwrap();
    assert!(shot2_resp.ok);

    let (ev2_name, created_ev2) = sse.next_named_event().await;
    assert_eq!(ev2_name, None);
    match created_ev2 {
        StreamEvent::MessageCreated {
            message,
            unread_count,
        } => {
            assert_eq!(unread_count, 0);
            assert_eq!(message.agent_peer, "unregistered-peer");
            assert_eq!(message.harness, HarnessKind::Other);
            assert_eq!(message.spoken_text, "Captured screenshot");
            assert_eq!(message.status, MessageStatus::Dismissed);
            assert_eq!(message.attachments.len(), 1);
        }
        other => panic!("expected MessageCreated, got {other:?}"),
    }

    // 3. Failed screenshot (ok=false) and non-screenshot actions (list, focus, list_monitors)
    //    must NOT create any thread messages.
    let before_count = state.store.list_messages(None, 50).unwrap().len();
    assert_eq!(before_count, 2);

    let non_persisting_cases: Vec<(&str, Option<&str>, bool, Option<String>)> = vec![
        ("screenshot", Some("active"), false, Some(uploaded.id.clone())),
        ("list", None, true, None),
        ("focus", Some("browser"), true, None),
        ("list_monitors", None, true, None),
    ];

    for (action, query, ok_flag, att_id) in non_persisting_cases {
        let c = client.clone();
        let u = format!("{base}/desktop/window");
        let action_owned = action.to_string();
        let query_owned = query.map(str::to_string);
        let h = tokio::spawn(async move {
            c.post(&u)
                .header(header::AUTHORIZATION, auth)
                .json(&WindowActionRequest {
                    action: action_owned,
                    device: None,
                    query: query_owned,
                    from_peer: Some("agent-shot-peer".to_string()),
                    wait_ms: Some(3000),
                })
                .send()
                .await
                .unwrap()
                .json::<WindowActionResponse>()
                .await
                .unwrap()
        });

        let (wa_name, wa_ev) = sse.next_named_event().await;
        assert_eq!(wa_name.as_deref(), Some("window_action"));
        let wa_id = match wa_ev {
            StreamEvent::WindowAction(wa) => wa.id,
            other => panic!("expected WindowAction for {action}, got {other:?}"),
        };

        client
            .post(format!("{base}/desktop/window/result"))
            .header(header::ORIGIN, "tauri://localhost")
            .json(&WindowActionResult {
                id: wa_id,
                ok: ok_flag,
                message: format!("result for {action}"),
                windows: None,
                monitors: None,
                attachment_id: att_id,
            })
            .send()
            .await
            .unwrap();

        let resp = h.await.unwrap();
        assert_eq!(resp.ok, ok_flag);
    }

    let after_messages = state.store.list_messages(None, 50).unwrap();
    assert_eq!(
        after_messages.len(),
        before_count,
        "failed screenshot and non-screenshot actions must not create thread messages"
    );
    assert_eq!(state.store.count_waiting().unwrap(), 0);
}

#[tokio::test]
async fn merged_sessions_dedupe_suppresses_shadow_agent_bus_peers_and_blocks_routing_hijack() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, Some("dedupe-secret"), TtsProviderKind::None);
    let state = AppState::from_config(config).unwrap();

    // Register canonical native VoxLoop session and hold an active waiter so it is listening.
    state
        .store
        .upsert_session(&RegisterSessionRequest {
            peer: "claude-game-2a58".to_string(),
            harness: HarnessKind::Claude,
            host: "devbox".to_string(),
            project: "game".to_string(),
            title: Some("Alpha Project".to_string()),
            nickname: None,
            listening: true,
        })
        .unwrap();
    let _waiter = state.acquire_session_waiter("claude-game-2a58").unwrap();

    // Seed agent-bus cache with shadow peers sharing suffix/title, an explicitly nicknamed peer,
    // and a genuinely distinct agent-bus peer.
    let now = Utc::now();
    {
        let mut cache = state.agent_bus_cache.lock().await;
        *cache = Some((
            std::time::Instant::now(),
            vec![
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
                    id: "agent-bus:claude-world-2a58".to_string(),
                    peer: "claude-world-2a58".to_string(),
                    harness: HarnessKind::Claude,
                    host: "devbox".to_string(),
                    project: "world".to_string(),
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
                    id: "agent-bus:claude-alias-9419".to_string(),
                    peer: "claude-alias-9419".to_string(),
                    harness: HarnessKind::Claude,
                    host: "devbox".to_string(),
                    project: "alias".to_string(),
                    title: Some("  alpha project  ".to_string()),
                    nickname: None,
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
                    id: "agent-bus:claude-docs-99ff".to_string(),
                    peer: "claude-docs-99ff".to_string(),
                    harness: HarnessKind::Claude,
                    host: "devbox".to_string(),
                    project: "docs".to_string(),
                    title: Some("Docs Review".to_string()),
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
                    id: "agent-bus:claude-custom-2a58".to_string(),
                    peer: "claude-custom-2a58".to_string(),
                    harness: HarnessKind::Claude,
                    host: "devbox".to_string(),
                    project: "custom".to_string(),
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
            ],
        ));
    }

    // Configure an explicit user nickname override for claude-custom-2a58.
    state
        .store
        .set_setting(
            "session_nicknames",
            r#"{"claude-custom-2a58":"Director"}"#,
        )
        .unwrap();

    let app = build_router(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");

    let sessions: Vec<RoutableSession> = client
        .get(format!("{base}/sessions"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let peers: Vec<&str> = sessions.iter().map(|s| s.peer.as_str()).collect();
    assert_eq!(peers.len(), 3, "expected canonical + distinct + nicknamed, got {peers:?}");
    assert!(peers.contains(&"claude-game-2a58"));
    assert!(peers.contains(&"claude-docs-99ff"));
    assert!(peers.contains(&"claude-custom-2a58"));
    assert!(!peers.contains(&"claude-films-2a58"));
    assert!(!peers.contains(&"claude-world-2a58"));
    assert!(!peers.contains(&"claude-alias-9419"));

    // Spoken words matching dropped shadow peer names ("Films...", "World...") must NOT match them.
    let match_resp: DispatchMatchResponse = client
        .post(format!("{base}/dispatch/match"))
        .json(&DispatchMatchRequest {
            transcript: "Films look great in the scene".to_string(),
            active_notify_peer: None,
            active_notify_age_secs: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        match_resp.matched.is_none(),
        "dropped shadow peer must not hijack spoken transcript, got {:?}",
        match_resp.matched
    );
    assert!(
        !match_resp
            .candidates
            .iter()
            .any(|c| c.session.peer == "claude-films-2a58" || c.session.peer == "claude-world-2a58")
    );
}

#[tokio::test]
async fn merged_sessions_dedupe_handles_historical_voices_same_nickname_and_title_only_bus_duplicates() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, Some("dedupe-live-secret"), TtsProviderKind::None);
    let state = AppState::from_config(config).unwrap();

    // 1. Canonical VoxLoop peer for "Mobile designer 3D"
    state
        .store
        .upsert_session(&RegisterSessionRequest {
            peer: "claude-mobile-designer".to_string(),
            harness: HarnessKind::Claude,
            host: "devbox".to_string(),
            project: "mobile-designer".to_string(),
            title: Some("Mobile designer 3D".to_string()),
            nickname: None,
            listening: true,
        })
        .unwrap();
    let _waiter_mobile = state.acquire_session_waiter("claude-mobile-designer").unwrap();

    // 2. Canonical VoxLoop peer for "Game Project" with nickname "Game"
    state
        .store
        .upsert_session(&RegisterSessionRequest {
            peer: "claude-game-2a58".to_string(),
            harness: HarnessKind::Claude,
            host: "devbox".to_string(),
            project: "game".to_string(),
            title: Some("Game Project".to_string()),
            nickname: Some("Game".to_string()),
            listening: true,
        })
        .unwrap();
    let _waiter_game = state.acquire_session_waiter("claude-game-2a58").unwrap();

    // Seed historical last_voice_id in SQLite for shadow & AgentBus-only peers.
    let now = Utc::now();
    for (id, peer) in [
        ("hist-voice-1", "claude-mobile-designer-fcc3"),
        ("hist-voice-2", "claude-commerce-sync"),
        ("hist-voice-3", "claude-java-rpg-2a58"),
    ] {
        state
            .store
            .insert_message(&VoiceMessage {
                id: id.to_string(),
                mode: MessageMode::Notify,
                status: MessageStatus::Replied,
                agent_peer: peer.to_string(),
                harness: HarnessKind::Claude,
                host: "devbox".to_string(),
                project: "proj".to_string(),
                session_title: Some("Historical".to_string()),
                sender_nickname: None,
                spoken_text: "Done".to_string(),
                lang: "en".to_string(),
                voice_id: "bm_george".to_string(),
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
                created_at: now - chrono::Duration::minutes(10),
                replied_at: Some(now - chrono::Duration::minutes(9)),
            })
            .unwrap();
    }

    // Seed agent-bus cache covering all 4 live-server scenarios.
    {
        let mut cache = state.agent_bus_cache.lock().await;
        *cache = Some((
            std::time::Instant::now(),
            vec![
                // Shadow of claude-mobile-designer (same title, historical last_voice_id + voice override) -> drop
                RoutableSession {
                    id: "agent-bus:claude-mobile-designer-fcc3".to_string(),
                    peer: "claude-mobile-designer-fcc3".to_string(),
                    harness: HarnessKind::Claude,
                    host: "devbox".to_string(),
                    project: "mobile-designer".to_string(),
                    title: Some("Mobile designer 3D".to_string()),
                    nickname: None,
                    source: SessionSource::AgentBus,
                    listening: false,
                    last_seen_at: now,
                    last_interaction_at: None,
                    last_voice_id: None,
                    assigned_voice: None,
                    voice_label: None,
                    voice_style_hint: None,
                },
                // Two AgentBus-only peers sharing non-generic title -> keep listening claude-commerce-sync
                RoutableSession {
                    id: "agent-bus:claude-commerce-sync".to_string(),
                    peer: "claude-commerce-sync".to_string(),
                    harness: HarnessKind::Claude,
                    host: "devbox".to_string(),
                    project: "commerce".to_string(),
                    title: Some("Commerce integration".to_string()),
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
                    id: "agent-bus:claude-mobile-designer-8f36".to_string(),
                    peer: "claude-mobile-designer-8f36".to_string(),
                    harness: HarnessKind::Claude,
                    host: "devbox".to_string(),
                    project: "mobile-designer".to_string(),
                    title: Some("Commerce integration".to_string()),
                    nickname: None,
                    source: SessionSource::AgentBus,
                    listening: false,
                    last_seen_at: now + chrono::Duration::seconds(15),
                    last_interaction_at: None,
                    last_voice_id: None,
                    assigned_voice: None,
                    voice_label: None,
                    voice_style_hint: None,
                },
                // Shadow of claude-game-2a58 with identical nickname override "Game" + old voice -> drop
                RoutableSession {
                    id: "agent-bus:claude-java-rpg-2a58".to_string(),
                    peer: "claude-java-rpg-2a58".to_string(),
                    harness: HarnessKind::Claude,
                    host: "devbox".to_string(),
                    project: "java-rpg".to_string(),
                    title: Some("Game Project".to_string()),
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
                // AgentBus peer with DISTINCT explicit user nickname override -> preserve
                RoutableSession {
                    id: "agent-bus:claude-custom-2a58".to_string(),
                    peer: "claude-custom-2a58".to_string(),
                    harness: HarnessKind::Claude,
                    host: "devbox".to_string(),
                    project: "custom".to_string(),
                    title: Some("Game Project".to_string()),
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
            ],
        ));
    }

    state
        .store
        .set_setting(
            "session_nicknames",
            r#"{"claude-java-rpg-2a58":"game","claude-custom-2a58":"Custom Alias"}"#,
        )
        .unwrap();
    state
        .store
        .set_setting(
            "tts_session_voices",
            r#"{"claude-mobile-designer-fcc3":"bm_george"}"#,
        )
        .unwrap();

    let app = build_router(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let sessions: Vec<RoutableSession> = client
        .get(format!("http://{addr}{API_PREFIX}/sessions"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let peers: Vec<&str> = sessions.iter().map(|s| s.peer.as_str()).collect();
    assert_eq!(
        peers.len(),
        4,
        "expected canonical mobile-designer, commerce-sync, game-2a58, and custom-2a58, got {peers:?}"
    );
    assert!(peers.contains(&"claude-mobile-designer"));
    assert!(peers.contains(&"claude-commerce-sync"));
    assert!(peers.contains(&"claude-game-2a58"));
    assert!(peers.contains(&"claude-custom-2a58"));
    assert!(!peers.contains(&"claude-mobile-designer-fcc3"));
    assert!(!peers.contains(&"claude-mobile-designer-8f36"));
    assert!(!peers.contains(&"claude-java-rpg-2a58"));
}

#[tokio::test]
async fn create_message_attachments_persist_broadcast_and_validate() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, Some("msg-att-secret"), TtsProviderKind::None);
    let state = AppState::from_config(config)
        .unwrap()
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");
    let auth = "Bearer msg-att-secret";

    // Connect SSE stream before posting the message.
    let sse_resp = client
        .get(format!("{base}/stream?device_id=web-att-1"))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);
    let mut sse = BufferedSseReader::new(sse_resp);
    let (_, snap) = sse.next_named_event().await;
    assert!(matches!(snap, StreamEvent::QueueSnapshot { .. }));

    // 1. Upload PNG attachment via multipart POST /api/v1/voice/attachments
    let png = minimal_png_bytes(80, 60);
    let boundary = "----voxloop-msg-att-boundary";
    let mut multipart_body = Vec::new();
    multipart_body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"preview.png\"\r\nContent-Type: image/png\r\n\r\n"
        )
        .as_bytes(),
    );
    multipart_body.extend_from_slice(&png);
    multipart_body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let upload_resp = client
        .post(format!("{base}/attachments"))
        .header(header::AUTHORIZATION, auth)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(multipart_body)
        .send()
        .await
        .unwrap();
    assert_eq!(upload_resp.status(), StatusCode::CREATED);
    let uploaded: UploadAttachmentResponse = upload_resp.json().await.unwrap();
    assert_eq!(uploaded.mime, "image/png");
    assert_eq!(uploaded.width, Some(80));
    assert_eq!(uploaded.height, Some(60));
    assert_eq!(uploaded.filename.as_deref(), Some("preview.png"));

    // 2. Create message with uploaded attachment_id (duplicate ID deduplicated cleanly)
    let mut req = sample_create_req(MessageMode::Notify, "Look at this screenshot.");
    req.attachment_ids = vec![uploaded.id.clone(), uploaded.id.clone()];
    let create_resp = client
        .post(format!("{base}/messages"))
        .header(header::AUTHORIZATION, auth)
        .json(&req)
        .send()
        .await
        .unwrap();
    assert_eq!(create_resp.status(), StatusCode::CREATED);
    let created: CreateMessageResponse = create_resp.json().await.unwrap();
    assert_eq!(created.message.attachments.len(), 1);
    let att = &created.message.attachments[0];
    assert_eq!(att.id, uploaded.id);
    assert_eq!(att.url, uploaded.url);
    assert_eq!(att.mime, "image/png");
    assert_eq!(att.width, Some(80));
    assert_eq!(att.height, Some(60));
    assert_eq!(att.bytes, png.len() as u64);
    assert_eq!(att.filename.as_deref(), Some("preview.png"));

    // 3. GET /api/v1/voice/messages/{id} persists and returns resolved AttachmentRef
    let fetched: VoiceMessage = client
        .get(format!("{base}/messages/{}", created.message.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(fetched.attachments, created.message.attachments);

    // 4. SSE MessageCreated event carries the resolved AttachmentRef
    let (_, ev) = sse.next_named_event().await;
    match ev {
        StreamEvent::MessageCreated { message, .. } => {
            assert_eq!(message.id, created.message.id);
            assert_eq!(message.attachments, created.message.attachments);
        }
        other => panic!("expected MessageCreated, got {other:?}"),
    }

    // 5. Unknown attachment_id -> 400 Bad Request
    let mut unknown_req = sample_create_req(MessageMode::Ask, "Missing attachment?");
    unknown_req.attachment_ids = vec!["att-01UNKNOWN000000000000000".to_string()];
    let unknown_resp = client
        .post(format!("{base}/messages"))
        .header(header::AUTHORIZATION, auth)
        .json(&unknown_req)
        .send()
        .await
        .unwrap();
    assert_eq!(unknown_resp.status(), StatusCode::BAD_REQUEST);

    // 6. Invalid attachment_id format -> 400 Bad Request
    let mut bad_fmt_req = sample_create_req(MessageMode::Notify, "Malformed id.");
    bad_fmt_req.attachment_ids = vec!["../escape".to_string()];
    let bad_fmt_resp = client
        .post(format!("{base}/messages"))
        .header(header::AUTHORIZATION, auth)
        .json(&bad_fmt_req)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_fmt_resp.status(), StatusCode::BAD_REQUEST);

    // 7. More than MAX_MESSAGE_ATTACHMENTS distinct IDs -> 400 Bad Request
    let mut ids = vec![uploaded.id.clone()];
    for i in 0..4u32 {
        let extra: UploadAttachmentResponse = client
            .post(format!("{base}/attachments"))
            .header(header::CONTENT_TYPE, "image/png")
            .body(minimal_png_bytes(16 + i, 16 + i))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        ids.push(extra.id);
    }
    let mut too_many_req = sample_create_req(MessageMode::Notify, "Too many files.");
    too_many_req.attachment_ids = ids;
    let too_many_resp = client
        .post(format!("{base}/messages"))
        .header(header::AUTHORIZATION, auth)
        .json(&too_many_req)
        .send()
        .await
        .unwrap();
    assert_eq!(too_many_resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn session_dispatch_stream_delivers_queued_and_live_and_tracks_listening() {
    let tmp = TempDir::new().unwrap();
    let config = test_config(&tmp, Some("stream-secret"), TtsProviderKind::None);
    let state = AppState::from_config(config)
        .unwrap()
        .with_agent_bus_enabled(false);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}{API_PREFIX}");
    let auth = "Bearer stream-secret";
    let peer = "agent-stream-01";

    // 1. Register the session
    let reg_resp = client
        .post(format!("{base}/sessions/register"))
        .header(header::AUTHORIZATION, auth)
        .json(&RegisterSessionRequest {
            peer: peer.to_string(),
            harness: HarnessKind::Claude,
            host: "dev-box".to_string(),
            project: "demo-repo".to_string(),
            title: Some("Stream test".to_string()),
            nickname: None,
            listening: true,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(reg_resp.status(), StatusCode::OK);

    // 2. Auth enforcement matches /sessions/{peer}/wait
    let unauth = client
        .get(format!("{base}/sessions/{peer}/stream"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 3. Pre-queue a dispatch before the SSE client connects
    let queued_send: DispatchSendResponse = client
        .post(format!("{base}/dispatch/send"))
        .json(&DispatchSendRequest {
            peer: peer.to_string(),
            source: SessionSource::Voxloop,
            text: "first queued command".to_string(),
            device_id: Some("phone-1".to_string()),
            attachment_ids: Vec::new(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!queued_send.recipient_listening);

    // 4. Connect persistent SSE dispatch stream
    let mut sse_resp = client
        .get(format!("{base}/sessions/{peer}/stream"))
        .header(header::AUTHORIZATION, auth)
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);
    let ct = sse_resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(ct.contains("text/event-stream"), "unexpected content-type: {ct}");

    let mut sse_buf = String::new();
    async fn next_dispatch_frame(
        resp: &mut reqwest::Response,
        buf: &mut String,
    ) -> (Option<String>, DispatchWaitResponse) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
        loop {
            if let Some(pos) = buf.find("\n\n") {
                let block = buf[..pos].to_string();
                buf.drain(..pos + 2);
                let mut event_name: Option<String> = None;
                let mut data_lines = Vec::new();
                for line in block.lines() {
                    let line = line.trim_end_matches('\r');
                    if let Some(rest) = line.strip_prefix("event:") {
                        event_name = Some(rest.trim().to_string());
                    } else if let Some(rest) = line.strip_prefix("data:") {
                        data_lines.push(rest.trim_start());
                    }
                }
                if !data_lines.is_empty() {
                    let payload = data_lines.join("\n");
                    let parsed: DispatchWaitResponse = serde_json::from_str(&payload)
                        .unwrap_or_else(|e| panic!("invalid dispatch SSE JSON ({e}): {payload}"));
                    return (event_name, parsed);
                }
                continue;
            }
            let chunk = tokio::time::timeout_at(deadline, resp.chunk())
                .await
                .expect("timed out waiting for dispatch SSE event")
                .expect("SSE chunk error")
                .expect("unexpected EOF on dispatch SSE stream");
            buf.push_str(&String::from_utf8_lossy(&chunk));
        }
    }

    // 5. Pre-queued dispatch drains immediately as `event: dispatch`
    let (ev1, batch1) = next_dispatch_frame(&mut sse_resp, &mut sse_buf).await;
    assert_eq!(ev1.as_deref(), Some("dispatch"));
    assert_eq!(batch1.peer, peer);
    assert!(!batch1.timed_out);
    assert_eq!(batch1.dispatches.len(), 1);
    assert_eq!(batch1.dispatches[0].text, "first queued command");

    // 6. Session `listening` stays stably `true` while SSE stream stays open
    let sessions_active: Vec<RoutableSession> = client
        .get(format!("{base}/sessions"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let sess_active = sessions_active
        .iter()
        .find(|s| s.peer == peer)
        .expect("registered session present");
    assert!(
        sess_active.listening,
        "expected listening=true while SSE stream is open"
    );

    // 7. Subsequent live POST /dispatch/send streams immediately over the same open SSE connection
    let live_send: DispatchSendResponse = client
        .post(format!("{base}/dispatch/send"))
        .json(&DispatchSendRequest {
            peer: peer.to_string(),
            source: SessionSource::Voxloop,
            text: "second live command".to_string(),
            device_id: Some("phone-1".to_string()),
            attachment_ids: Vec::new(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        live_send.recipient_listening,
        "expected recipient_listening=true for live SSE stream"
    );

    let (ev2, batch2) = next_dispatch_frame(&mut sse_resp, &mut sse_buf).await;
    assert_eq!(ev2.as_deref(), Some("dispatch"));
    assert_eq!(batch2.dispatches.len(), 1);
    assert_eq!(batch2.dispatches[0].text, "second live command");

    // 8. Dropping the SSE client cleanly drops the SessionWaiterGuard -> listening becomes false
    drop(sse_resp);

    let mut dropped = false;
    for _ in 0..100 {
        let sessions_after: Vec<RoutableSession> = client
            .get(format!("{base}/sessions"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if sessions_after
            .iter()
            .find(|s| s.peer == peer)
            .is_some_and(|s| !s.listening)
        {
            dropped = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        dropped,
        "expected listening to drop to false after SSE client disconnects"
    );
}
