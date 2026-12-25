use chrono::Utc;
use serde_json::Value;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use voxloop_core::{
    AttachmentRef, BrowserActionRequest, BrowserActionResponse, CreateMessageRequest,
    CreateMessageResponse, DesktopMonitorInfo, DesktopWindowInfo, DeviceInfo, DispatchWaitResponse,
    HarnessKind,
    InboundDispatch, MessageLink, MessageMode, MessageStatus, OpenUrlRequest, OpenUrlResponse,
    RegisterSessionRequest, ReplyRequest, ReplyResponse, ReplyVia, RoutableSession, SessionSource,
    TvPictureSettings, UploadAttachmentResponse, VoiceMessage, VoicePreset, VoicesCatalogResponse,
    WaitResponse, WindowActionRequest, WindowActionResponse,
};

fn voxloop_bin() -> &'static str {
    env!("CARGO_BIN_EXE_voxloop")
}

fn sample_message(id: &str, mode: MessageMode, status: MessageStatus, text: &str) -> VoiceMessage {
    VoiceMessage {
        id: id.to_string(),
        mode,
        status,
        agent_peer: "agy-demo-1234".to_string(),
        harness: HarnessKind::Agy,
        host: "worker-1".to_string(),
        project: "demo".to_string(),
        session_title: Some("Deploy check".to_string()),
        sender_nickname: None,
        spoken_text: text.to_string(),
        lang: "en".to_string(),
        voice_id: "af_heart".to_string(),
        choices: vec!["Deploy".to_string(), "Hold".to_string()],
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
        created_at: Utc::now(),
        replied_at: None,
    }
}

struct CapturedHttpRequest {
    method: String,
    target: String,
    headers: String,
    body: String,
    raw_body: Vec<u8>,
}

async fn read_http_request(stream: &mut tokio::net::TcpStream) -> Option<CapturedHttpRequest> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end;

    loop {
        let n = stream.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos;
            break;
        }
    }

    let headers = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = headers.lines();
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();

    let content_length: usize = lines
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            if k.trim().eq_ignore_ascii_case("content-length") {
                v.trim().parse().ok()
            } else {
                None
            }
        })
        .unwrap_or(0);

    let body_start = header_end + 4;
    while buf.len() < body_start + content_length {
        let n = stream.read(&mut tmp).await.ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
    }

    let raw_body = buf[body_start..body_start + content_length].to_vec();
    let body = String::from_utf8_lossy(&raw_body).to_string();
    Some(CapturedHttpRequest {
        method,
        target,
        headers,
        body,
        raw_body,
    })
}

async fn send_json_response(
    stream: &mut tokio::net::TcpStream,
    status: &str,
    body: &str,
) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.flush().await;
}

#[tokio::test]
async fn ask_wait_exits_0_when_reply_arrives_after_wait_slice() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let wait_calls = Arc::new(AtomicUsize::new(0));
    let wait_calls_srv = Arc::clone(&wait_calls);

    let server = tokio::spawn(async move {
        // Expect 1 POST /messages + 2 GET /messages/<id>/wait (first times out, second replies)
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();

            assert!(
                req.headers
                    .to_ascii_lowercase()
                    .contains("authorization: bearer test-token"),
                "expected bearer auth header, got: {}",
                req.headers
            );

            if req.method == "POST" && req.target == "/api/v1/voice/messages" {
                let parsed: CreateMessageRequest = serde_json::from_str(&req.body).unwrap();
                assert_eq!(parsed.mode, MessageMode::Ask);
                assert_eq!(parsed.choices, vec!["Deploy", "Hold"]);
                let resp = CreateMessageResponse {
                    message: sample_message(
                        "msg-01TESTREPLY",
                        MessageMode::Ask,
                        MessageStatus::Waiting,
                        &parsed.spoken_text,
                    ),
                    tts_warning: None,
                    assigned_voice: None,
                    voice_label: None,
                    voice_style_hint: None,
                };
                send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap())
                    .await;
            } else if req.method == "GET"
                && req.target.starts_with("/api/v1/voice/messages/msg-01TESTREPLY/wait?timeout=")
            {
                let n = wait_calls_srv.fetch_add(1, Ordering::SeqCst);
                let resp = if n == 0 {
                    WaitResponse {
                        id: "msg-01TESTREPLY".to_string(),
                        status: MessageStatus::Waiting,
                        reply: None,
                        via: None,
                        reply_attachments: Vec::new(),
                        replied_at: None,
                        timed_out: true,
                    }
                } else {
                    WaitResponse {
                        id: "msg-01TESTREPLY".to_string(),
                        status: MessageStatus::Replied,
                        reply: Some("Deploy now".to_string()),
                        via: Some(ReplyVia::Voice),
                        reply_attachments: Vec::new(),
                        replied_at: Some(Utc::now()),
                        timed_out: false,
                    }
                };
                send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap())
                    .await;
            } else {
                panic!("unexpected request: {} {}", req.method, req.target);
            }
        }
    });

    let server_url = format!("http://{addr}");
    let output = tokio::task::spawn_blocking(move || {
        Command::new(voxloop_bin())
            .args([
                "ask",
                "Staging is green. Deploy now or hold?",
                "--choices",
                "Deploy,Hold",
                "--wait",
                "--timeout",
                "5s",
                "--server",
                &server_url,
                "--token",
                "test-token",
            ])
            .output()
            .unwrap()
    })
    .await
    .unwrap();

    server.await.unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "Deploy now");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("msg-01TESTREPLY"),
        "expected stderr to mention message id for voxloop done"
    );
    assert!(
        stderr.contains("voxloop hint: speak first")
            && stderr.contains("contractions")
            && stderr.contains("\"...\""),
        "expected post-reply speech & workflow hint on stderr, got: {stderr}"
    );
    assert_eq!(wait_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn ask_wait_exits_4_on_timeout_and_prints_json() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let Some(req) = read_http_request(&mut stream).await else {
                    return;
                };
                if req.method == "POST" && req.target == "/api/v1/voice/messages" {
                    let parsed: CreateMessageRequest = serde_json::from_str(&req.body).unwrap();
                    let resp = CreateMessageResponse {
                        message: sample_message(
                            "msg-01TIMEOUT",
                            MessageMode::Ask,
                            MessageStatus::Waiting,
                            &parsed.spoken_text,
                        ),
                        tts_warning: None,
                        assigned_voice: None,
                        voice_label: None,
                        voice_style_hint: None,
                    };
                    send_json_response(
                        &mut stream,
                        "200 OK",
                        &serde_json::to_string(&resp).unwrap(),
                    )
                    .await;
                } else if req.method == "GET"
                    && req.target.starts_with("/api/v1/voice/messages/msg-01TIMEOUT/wait?timeout=")
                {
                    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                    let resp = WaitResponse {
                        id: "msg-01TIMEOUT".to_string(),
                        status: MessageStatus::Waiting,
                        reply: None,
                        via: None,
                        reply_attachments: Vec::new(),
                        replied_at: None,
                        timed_out: true,
                    };
                    send_json_response(
                        &mut stream,
                        "200 OK",
                        &serde_json::to_string(&resp).unwrap(),
                    )
                    .await;
                }
            });
        }
    });

    let server_url = format!("http://{addr}");
    let output = tokio::task::spawn_blocking(move || {
        Command::new(voxloop_bin())
            .args([
                "ask",
                "Still waiting on approval.",
                "--wait",
                "--timeout",
                "200ms",
                "--json",
                "--server",
                &server_url,
            ])
            .output()
            .unwrap()
    })
    .await
    .unwrap();

    server.abort();

    assert_eq!(
        output.status.code(),
        Some(4),
        "expected exit 4 on timeout; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed: Value = serde_json::from_slice(&output.stdout).expect("valid timeout JSON");
    assert_eq!(parsed["id"], "msg-01TIMEOUT");
    assert_eq!(parsed["timed_out"], true);
}

#[tokio::test]
async fn ask_warns_non_blockingly_on_code_fence_and_supports_stdin() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let req = read_http_request(&mut stream).await.unwrap();
        assert_eq!(req.method, "POST");
        assert_eq!(req.target, "/api/v1/voice/messages");
        let parsed: CreateMessageRequest = serde_json::from_str(&req.body).unwrap();
        assert!(parsed.spoken_text.contains("```"));
        let resp = CreateMessageResponse {
            message: sample_message(
                "msg-01WARN",
                MessageMode::Ask,
                MessageStatus::Waiting,
                &parsed.spoken_text,
            ),
            tts_warning: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        };
        send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
    });

    let server_url = format!("http://{addr}");
    let output = tokio::task::spawn_blocking(move || {
        let mut child = Command::new(voxloop_bin())
            .args(["ask", "--stdin", "--server", &server_url])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(b"Should I run this?\n```sh\necho hi\n```")
            .unwrap();
        child.wait_with_output().unwrap()
    })
    .await
    .unwrap();

    server.await.unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "msg-01WARN");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("code fences"),
        "expected gentle stderr warning, got: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn notify_reply_done_and_list_hit_expected_endpoints() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        for _ in 0..4 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            match (req.method.as_str(), req.target.as_str()) {
                ("POST", "/api/v1/voice/messages") => {
                    let parsed: CreateMessageRequest = serde_json::from_str(&req.body).unwrap();
                    assert_eq!(parsed.mode, MessageMode::Notify);
                    let resp = CreateMessageResponse {
                        message: sample_message(
                            "msg-01NOTIFY",
                            MessageMode::Notify,
                            MessageStatus::Waiting,
                            &parsed.spoken_text,
                        ),
                        tts_warning: None,
                        assigned_voice: None,
                        voice_label: None,
                        voice_style_hint: None,
                    };
                    send_json_response(
                        &mut stream,
                        "200 OK",
                        &serde_json::to_string(&resp).unwrap(),
                    )
                    .await;
                }
                ("POST", "/api/v1/voice/messages/msg-01NOTIFY/reply") => {
                    let parsed: ReplyRequest = serde_json::from_str(&req.body).unwrap();
                    assert_eq!(parsed.via, ReplyVia::Text);
                    assert_eq!(parsed.text, "Sounds good");
                    let mut msg = sample_message(
                        "msg-01NOTIFY",
                        MessageMode::Ask,
                        MessageStatus::Replied,
                        "orig",
                    );
                    msg.reply_text = Some(parsed.text);
                    msg.reply_via = Some(ReplyVia::Text);
                    let resp = ReplyResponse { message: msg };
                    send_json_response(
                        &mut stream,
                        "200 OK",
                        &serde_json::to_string(&resp).unwrap(),
                    )
                    .await;
                }
                ("POST", "/api/v1/voice/messages/msg-01NOTIFY/dismiss") => {
                    send_json_response(
                        &mut stream,
                        "200 OK",
                        r#"{"id":"msg-01NOTIFY","status":"dismissed"}"#,
                    )
                    .await;
                }
                ("GET", "/api/v1/voice/messages?status=waiting") => {
                    let msgs = vec![
                        sample_message(
                            "msg-01WAIT",
                            MessageMode::Ask,
                            MessageStatus::Waiting,
                            "Open question",
                        ),
                        sample_message(
                            "msg-01DONE",
                            MessageMode::Ask,
                            MessageStatus::Replied,
                            "Already answered",
                        ),
                    ];
                    send_json_response(
                        &mut stream,
                        "200 OK",
                        &serde_json::to_string(&msgs).unwrap(),
                    )
                    .await;
                }
                other => panic!("unexpected request: {other:?}"),
            }
        }
    });

    let server_url = format!("http://{addr}");
    let url_clone = server_url.clone();
    tokio::task::spawn_blocking(move || {
        let out = Command::new(voxloop_bin())
            .args(["notify", "Build passed cleanly.", "--server", &url_clone])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "msg-01NOTIFY");

        let out = Command::new(voxloop_bin())
            .args([
                "reply",
                "msg-01NOTIFY",
                "Sounds good",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0));

        let out = Command::new(voxloop_bin())
            .args(["done", "msg-01NOTIFY", "--server", &url_clone])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0));

        let out = Command::new(voxloop_bin())
            .args(["list", "--json", "--server", &url_clone])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0));
        let list: Vec<VoiceMessage> = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "msg-01WAIT");
    })
    .await
    .unwrap();

    server.await.unwrap();
}

#[test]
fn config_set_and_show_and_whoami_work_end_to_end() {
    let xdg_dir = std::env::temp_dir().join(format!(
        "voxloop-cli-xdg-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&xdg_dir);

    let set_out = Command::new(voxloop_bin())
        .env("XDG_CONFIG_HOME", &xdg_dir)
        .env_remove("VOXLOOP_SERVER")
        .env_remove("VOXLOOP_TOKEN")
        .args([
            "config",
            "set",
            "--server",
            "https://voice.example.ts.net/",
            "--token",
            "secret-token-99",
        ])
        .output()
        .unwrap();
    assert_eq!(
        set_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&set_out.stderr)
    );

    let show_out = Command::new(voxloop_bin())
        .env("XDG_CONFIG_HOME", &xdg_dir)
        .env_remove("VOXLOOP_SERVER")
        .env_remove("VOXLOOP_TOKEN")
        .args(["config", "show", "--json"])
        .output()
        .unwrap();
    assert_eq!(show_out.status.code(), Some(0));
    let show_json: Value = serde_json::from_slice(&show_out.stdout).unwrap();
    assert_eq!(show_json["server_url"], "https://voice.example.ts.net");
    assert_eq!(show_json["server_url_source"], "config");
    assert_eq!(show_json["token_set"], true);
    assert_eq!(show_json["token_source"], "config");

    let whoami_out = Command::new(voxloop_bin())
        .env("HOME", &xdg_dir)
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_LS_ADDRESS")
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .env_remove("HERMES_SESSION_ID")
        .env_remove("HERMES_AGENT")
        .env("OPENCODE_SESSION_ID", "9f8e7d6c")
        .args(["whoami", "--project", "billing", "--json"])
        .output()
        .unwrap();
    assert_eq!(whoami_out.status.code(), Some(0));
    let whoami_json: Value = serde_json::from_slice(&whoami_out.stdout).unwrap();
    assert_eq!(whoami_json["harness"], "opencode");
    assert_eq!(whoami_json["project"], "billing");
    assert_eq!(whoami_json["agent_peer"], "opencode-billing-9f8e");
    assert!(whoami_json["voice_id"].as_str().unwrap().contains('_'));

    let _ = std::fs::remove_dir_all(&xdg_dir);
}

#[tokio::test]
async fn listen_registers_and_exits_0_on_dispatch_and_4_on_timeout_and_sessions_lists() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let wait_calls = Arc::new(AtomicUsize::new(0));
    let wait_calls_srv = Arc::clone(&wait_calls);

    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let wait_calls_req = Arc::clone(&wait_calls_srv);
            tokio::spawn(async move {
                let Some(req) = read_http_request(&mut stream).await else {
                    return;
                };
                match (req.method.as_str(), req.target.as_str()) {
                    ("GET", "/api/v1/voice/sessions") => {
                        let sessions = vec![RoutableSession {
                            id: "voxloop:agy-demo-1234".to_string(),
                            peer: "agy-demo-1234".to_string(),
                            harness: HarnessKind::Agy,
                            host: "worker-1".to_string(),
                            project: "demo".to_string(),
                            title: Some("Demo task".to_string()),
                            nickname: None,
                            source: SessionSource::Voxloop,
                            listening: true,
                            last_seen_at: Utc::now(),
                            last_interaction_at: None,
                            last_voice_id: None,
                            assigned_voice: None,
                            voice_label: None,
                            voice_style_hint: None,
                        }];
                        send_json_response(
                            &mut stream,
                            "200 OK",
                            &serde_json::to_string(&sessions).unwrap(),
                        )
                        .await;
                    }
                    ("POST", "/api/v1/voice/sessions/register") => {
                        let parsed: RegisterSessionRequest =
                            serde_json::from_str(&req.body).unwrap();
                        assert!(parsed.listening);
                        let resp = RoutableSession {
                            id: format!("voxloop:{}", parsed.peer),
                            peer: parsed.peer,
                            harness: parsed.harness,
                            host: parsed.host,
                            project: parsed.project,
                            title: parsed.title,
                            nickname: parsed.nickname,
                            source: SessionSource::Voxloop,
                            listening: true,
                            last_seen_at: Utc::now(),
                            last_interaction_at: None,
                            last_voice_id: None,
                            assigned_voice: None,
                            voice_label: None,
                            voice_style_hint: None,
                        };
                        send_json_response(
                            &mut stream,
                            "200 OK",
                            &serde_json::to_string(&resp).unwrap(),
                        )
                        .await;
                    }
                    ("GET", target)
                        if target.starts_with("/api/v1/voice/sessions/agy-demo-1234/wait?timeout=") =>
                    {
                        let n = wait_calls_req.fetch_add(1, Ordering::SeqCst);
                        let resp = if n == 0 {
                            DispatchWaitResponse {
                                peer: "agy-demo-1234".to_string(),
                                dispatches: Vec::new(),
                                timed_out: true,
                                assigned_voice: None,
                                voice_label: None,
                                voice_style_hint: None,
                            }
                        } else {
                            DispatchWaitResponse {
                                peer: "agy-demo-1234".to_string(),
                                dispatches: vec![InboundDispatch {
                                    id: "disp-01TEST".to_string(),
                                    peer: "agy-demo-1234".to_string(),
                                    text: "add a retry button".to_string(),
                                    from_device: Some("phone-1".to_string()),
                                    created_at: Utc::now(),
                                    attachments: Vec::new(),
                                }],
                                timed_out: false,
                                assigned_voice: None,
                                voice_label: None,
                                voice_style_hint: None,
                            }
                        };
                        send_json_response(
                            &mut stream,
                            "200 OK",
                            &serde_json::to_string(&resp).unwrap(),
                        )
                        .await;
                    }
                    ("GET", target)
                        if target.starts_with("/api/v1/voice/sessions/agy-timeout/wait?timeout=") =>
                    {
                        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                        let resp = DispatchWaitResponse {
                            peer: "agy-timeout".to_string(),
                            dispatches: Vec::new(),
                            timed_out: true,
                            assigned_voice: None,
                            voice_label: None,
                            voice_style_hint: None,
                        };
                        send_json_response(
                            &mut stream,
                            "200 OK",
                            &serde_json::to_string(&resp).unwrap(),
                        )
                        .await;
                    }
                    other => panic!("unexpected request: {other:?}"),
                }
            });
        }
    });

    let server_url = format!("http://{addr}");
    let url_clone = server_url.clone();
    tokio::task::spawn_blocking(move || {
        // 1. voxloop sessions --json
        let sess_out = Command::new(voxloop_bin())
            .args(["sessions", "--json", "--server", &url_clone])
            .output()
            .unwrap();
        assert_eq!(sess_out.status.code(), Some(0));
        let sessions: Vec<RoutableSession> = serde_json::from_slice(&sess_out.stdout).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].peer, "agy-demo-1234");

        // 2. voxloop listen receives dispatch after 1 empty slice and exits 0 with JSON
        let listen_out = Command::new(voxloop_bin())
            .args([
                "listen",
                "--peer",
                "agy-demo-1234",
                "--timeout",
                "5s",
                "--json",
                "--server",
                &url_clone,
                "--token",
                "test-token",
            ])
            .output()
            .unwrap();
        assert_eq!(
            listen_out.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&listen_out.stderr)
        );
        let parsed: DispatchWaitResponse = serde_json::from_slice(&listen_out.stdout).unwrap();
        assert!(!parsed.timed_out);
        assert_eq!(parsed.dispatches.len(), 1);
        assert_eq!(parsed.dispatches[0].text, "add a retry button");
        let listen_stderr = String::from_utf8_lossy(&listen_out.stderr);
        let listening_pos = listen_stderr
            .find("voxloop: listening as agy-demo-1234")
            .expect("expected listening banner on stderr");
        let workflow_pos = listen_stderr
            .find("voxloop hint: workflow")
            .expect("expected startup workflow hint on stderr");
        let speech_pos = listen_stderr
            .find("voxloop hint: speech")
            .expect("expected startup speech hint on stderr");
        let dispatch_pos = listen_stderr
            .find("voxloop hint: speak first & re-arm")
            .expect("expected post-dispatch hint on stderr");
        assert!(
            listening_pos < workflow_pos && workflow_pos < speech_pos && speech_pos < dispatch_pos,
            "expected startup hints right after listening banner and dispatch hint after, got:\n{listen_stderr}"
        );
        assert!(
            listen_stderr.contains("contractions")
                && listen_stderr.contains("\"...\"")
                && listen_stderr.contains("--link"),
            "expected natural speech & link guidance on stderr, got:\n{listen_stderr}"
        );

        // 3. voxloop listen exits 4 on timeout (startup hints on stderr, no post-dispatch hint, stdout pure JSON)
        let timeout_out = Command::new(voxloop_bin())
            .args([
                "listen",
                "--peer",
                "agy-timeout",
                "--timeout",
                "200ms",
                "--json",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        assert_eq!(
            timeout_out.status.code(),
            Some(4),
            "stderr: {}",
            String::from_utf8_lossy(&timeout_out.stderr)
        );
        let timed: DispatchWaitResponse = serde_json::from_slice(&timeout_out.stdout).unwrap();
        assert!(timed.timed_out);
        assert!(timed.dispatches.is_empty());
        let timeout_stderr = String::from_utf8_lossy(&timeout_out.stderr);
        assert!(
            timeout_stderr.contains("voxloop hint: workflow")
                && timeout_stderr.contains("voxloop hint: speech"),
            "expected startup hints on stderr even on timeout, got:\n{timeout_stderr}"
        );
        assert!(
            !timeout_stderr.contains("voxloop hint: speak first & re-arm"),
            "did not expect post-dispatch hint on timeout, got:\n{timeout_stderr}"
        );
    })
    .await
    .unwrap();

    server.abort();
    assert_eq!(wait_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn ask_and_notify_send_repeatable_links_and_reject_invalid_scheme() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        for expected_mode in [MessageMode::Ask, MessageMode::Notify] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert_eq!(req.method, "POST");
            assert_eq!(req.target, "/api/v1/voice/messages");
            let parsed: CreateMessageRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.mode, expected_mode);
            assert_eq!(
                parsed.links,
                vec![
                    MessageLink {
                        label: "Review Plan".to_string(),
                        url: "https://artifacts.example.com/plan".to_string(),
                    },
                    MessageLink {
                        label: "Open example.com".to_string(),
                        url: "https://example.com/logs?foo=bar&page=2".to_string(),
                    },
                ]
            );
            let mut msg = sample_message(
                "msg-01LINKS",
                expected_mode,
                MessageStatus::Waiting,
                &parsed.spoken_text,
            );
            msg.links = parsed.links;
            let resp = CreateMessageResponse {
                message: msg,
                tts_warning: None,
                assigned_voice: None,
                voice_label: None,
                voice_style_hint: None,
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap())
                .await;
        }
    });

    let server_url = format!("http://{addr}");
    let url_clone = server_url.clone();
    tokio::task::spawn_blocking(move || {
        // 1. voxloop ask with repeatable --link (Label=URL and bare URL with query params)
        let ask_out = Command::new(voxloop_bin())
            .args([
                "ask",
                "Ready to approve the release?",
                "--link",
                "Review Plan=https://artifacts.example.com/plan",
                "--link",
                "https://example.com/logs?foo=bar&page=2",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        assert_eq!(
            ask_out.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&ask_out.stderr)
        );

        // 2. voxloop notify with repeatable --link
        let notify_out = Command::new(voxloop_bin())
            .args([
                "notify",
                "Build completed cleanly.",
                "--link",
                "Review Plan=https://artifacts.example.com/plan",
                "--link",
                "https://example.com/logs?foo=bar&page=2",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        assert_eq!(
            notify_out.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&notify_out.stderr)
        );

        // 3. Invalid scheme is rejected locally with exit code 1
        let bad_out = Command::new(voxloop_bin())
            .args([
                "notify",
                "Should fail locally.",
                "--link",
                "javascript:alert(1)",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        assert_eq!(bad_out.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&bad_out.stderr).contains("http:// or https://"),
            "stderr: {}",
            String::from_utf8_lossy(&bad_out.stderr)
        );
    })
    .await
    .unwrap();

    server.await.unwrap();
}

#[tokio::test]
async fn ask_and_notify_forward_speed_and_reject_out_of_range_locally() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        for (expected_mode, expected_speed) in [
            (MessageMode::Notify, Some(1.25_f32)),
            (MessageMode::Ask, Some(1.15_f32)),
            (MessageMode::Notify, None),
        ] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert_eq!(req.method, "POST");
            assert_eq!(req.target, "/api/v1/voice/messages");
            let raw_json: Value = serde_json::from_str(&req.body).unwrap();
            match expected_speed {
                Some(spd) => {
                    let actual = raw_json["speed"]
                        .as_f64()
                        .expect("expected speed field in request JSON");
                    assert!(
                        (actual - f64::from(spd)).abs() < 0.001,
                        "expected speed {spd}, got {actual}"
                    );
                }
                None => {
                    assert!(
                        raw_json.get("speed").is_none(),
                        "expected speed omitted when flag not passed, got: {raw_json}"
                    );
                }
            }
            let parsed: CreateMessageRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.mode, expected_mode);
            assert_eq!(parsed.speed, expected_speed);
            let resp = CreateMessageResponse {
                message: sample_message(
                    "msg-01SPEED",
                    expected_mode,
                    MessageStatus::Waiting,
                    &parsed.spoken_text,
                ),
                tts_warning: None,
                assigned_voice: None,
                voice_label: None,
                voice_style_hint: None,
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap())
                .await;
        }
    });

    let server_url = format!("http://{addr}");
    let url_clone = server_url.clone();
    tokio::task::spawn_blocking(move || {
        // 1. voxloop notify --speed 1.25 forwards speed: 1.25
        let notify_out = Command::new(voxloop_bin())
            .args([
                "notify",
                "Fast status update.",
                "--speed",
                "1.25",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        assert_eq!(
            notify_out.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&notify_out.stderr)
        );

        // 2. voxloop ask --speed 1.15 forwards speed: 1.15
        let ask_out = Command::new(voxloop_bin())
            .args([
                "ask",
                "Ship now?",
                "--speed",
                "1.15",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        assert_eq!(
            ask_out.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&ask_out.stderr)
        );

        // 3. Omitting --speed omits the speed field
        let default_out = Command::new(voxloop_bin())
            .args(["notify", "Default speed update.", "--server", &url_clone])
            .output()
            .unwrap();
        assert_eq!(
            default_out.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&default_out.stderr)
        );

        // 4. Out-of-range --speed fails locally with exit code 1 (does not hit server)
        for (subcmd, bad_speed) in [("notify", "3.0"), ("ask", "0.5"), ("notify", "NaN")] {
            let bad_out = Command::new(voxloop_bin())
                .args([
                    subcmd,
                    "Should fail locally.",
                    "--speed",
                    bad_speed,
                    "--server",
                    &url_clone,
                ])
                .output()
                .unwrap();
            assert_eq!(
                bad_out.status.code(),
                Some(1),
                "expected exit 1 for {subcmd} --speed {bad_speed}; stderr: {}",
                String::from_utf8_lossy(&bad_out.stderr)
            );
            let stderr = String::from_utf8_lossy(&bad_out.stderr);
            assert!(
                stderr.contains("0.75") && stderr.contains("1.50"),
                "expected valid range in stderr for {subcmd} --speed {bad_speed}, got: {stderr}"
            );
        }
    })
    .await
    .unwrap();

    server.await.unwrap();
}

#[tokio::test]
async fn ask_notify_and_listen_forward_name_as_nickname() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        for step in 0..4 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            match step {
                0 => {
                    assert_eq!(req.method, "POST");
                    assert_eq!(req.target, "/api/v1/voice/messages");
                    let raw: Value = serde_json::from_str(&req.body).unwrap();
                    assert_eq!(raw["nickname"], "John");
                    let parsed: CreateMessageRequest = serde_json::from_str(&req.body).unwrap();
                    assert_eq!(parsed.mode, MessageMode::Ask);
                    assert_eq!(parsed.nickname.as_deref(), Some("John"));
                    let resp = CreateMessageResponse {
                        message: sample_message(
                            "msg-01NAME-ASK",
                            MessageMode::Ask,
                            MessageStatus::Waiting,
                            &parsed.spoken_text,
                        ),
                        tts_warning: None,
                        assigned_voice: None,
                        voice_label: None,
                        voice_style_hint: None,
                    };
                    send_json_response(
                        &mut stream,
                        "200 OK",
                        &serde_json::to_string(&resp).unwrap(),
                    )
                    .await;
                }
                1 => {
                    assert_eq!(req.method, "POST");
                    assert_eq!(req.target, "/api/v1/voice/messages");
                    let raw: Value = serde_json::from_str(&req.body).unwrap();
                    assert_eq!(raw["nickname"], "John");
                    let parsed: CreateMessageRequest = serde_json::from_str(&req.body).unwrap();
                    assert_eq!(parsed.mode, MessageMode::Notify);
                    assert_eq!(parsed.nickname.as_deref(), Some("John"));
                    let resp = CreateMessageResponse {
                        message: sample_message(
                            "msg-01NAME-NOTIFY",
                            MessageMode::Notify,
                            MessageStatus::Waiting,
                            &parsed.spoken_text,
                        ),
                        tts_warning: None,
                        assigned_voice: None,
                        voice_label: None,
                        voice_style_hint: None,
                    };
                    send_json_response(
                        &mut stream,
                        "200 OK",
                        &serde_json::to_string(&resp).unwrap(),
                    )
                    .await;
                }
                2 => {
                    assert_eq!(req.method, "POST");
                    assert_eq!(req.target, "/api/v1/voice/sessions/register");
                    let raw: Value = serde_json::from_str(&req.body).unwrap();
                    assert_eq!(raw["nickname"], "John");
                    let parsed: RegisterSessionRequest = serde_json::from_str(&req.body).unwrap();
                    assert_eq!(parsed.nickname.as_deref(), Some("John"));
                    let resp = RoutableSession {
                        id: format!("voxloop:{}", parsed.peer),
                        peer: parsed.peer,
                        harness: parsed.harness,
                        host: parsed.host,
                        project: parsed.project,
                        title: parsed.title,
                        nickname: parsed.nickname,
                        source: SessionSource::Voxloop,
                        listening: true,
                        last_seen_at: Utc::now(),
                        last_interaction_at: None,
                        last_voice_id: None,
                        assigned_voice: None,
                        voice_label: None,
                        voice_style_hint: None,
                    };
                    send_json_response(
                        &mut stream,
                        "200 OK",
                        &serde_json::to_string(&resp).unwrap(),
                    )
                    .await;
                }
                3 => {
                    assert_eq!(req.method, "GET");
                    assert!(req.target.starts_with("/api/v1/voice/sessions/agy-john-1234/wait?"));
                    let resp = DispatchWaitResponse {
                        peer: "agy-john-1234".to_string(),
                        dispatches: vec![InboundDispatch {
                            id: "disp-01JOHN".to_string(),
                            peer: "agy-john-1234".to_string(),
                            text: "check tests".to_string(),
                            from_device: None,
                            created_at: Utc::now(),
                            attachments: Vec::new(),
                        }],
                        timed_out: false,
                        assigned_voice: None,
                        voice_label: None,
                        voice_style_hint: None,
                    };
                    send_json_response(
                        &mut stream,
                        "200 OK",
                        &serde_json::to_string(&resp).unwrap(),
                    )
                    .await;
                }
                _ => unreachable!(),
            }
        }
    });

    let server_url = format!("http://{addr}");
    let url_clone = server_url.clone();
    tokio::task::spawn_blocking(move || {
        let ask_out = Command::new(voxloop_bin())
            .args([
                "ask",
                "Ready to deploy?",
                "--name",
                "John",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        assert_eq!(
            ask_out.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&ask_out.stderr)
        );

        let notify_out = Command::new(voxloop_bin())
            .args([
                "notify",
                "Build finished.",
                "--name",
                "John",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        assert_eq!(
            notify_out.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&notify_out.stderr)
        );

        let listen_out = Command::new(voxloop_bin())
            .args([
                "listen",
                "--peer",
                "agy-john-1234",
                "--name",
                "John",
                "--timeout",
                "2s",
                "--json",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        assert_eq!(
            listen_out.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&listen_out.stderr)
        );
    })
    .await
    .unwrap();

    server.await.unwrap();
}

#[tokio::test]
async fn ask_wait_json_keeps_stdout_pure_json_and_writes_reply_hint_to_stderr() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            if req.method == "POST" && req.target == "/api/v1/voice/messages" {
                let parsed: CreateMessageRequest = serde_json::from_str(&req.body).unwrap();
                let resp = CreateMessageResponse {
                    message: sample_message(
                        "msg-01JSONHINT",
                        MessageMode::Ask,
                        MessageStatus::Waiting,
                        &parsed.spoken_text,
                    ),
                    tts_warning: None,
                    assigned_voice: None,
                    voice_label: None,
                    voice_style_hint: None,
                };
                send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap())
                    .await;
            } else if req.method == "GET"
                && req
                    .target
                    .starts_with("/api/v1/voice/messages/msg-01JSONHINT/wait?timeout=")
            {
                let resp = WaitResponse {
                    id: "msg-01JSONHINT".to_string(),
                    status: MessageStatus::Replied,
                    reply: Some("Ship it".to_string()),
                    via: Some(ReplyVia::Choice),
                    reply_attachments: Vec::new(),
                    replied_at: Some(Utc::now()),
                    timed_out: false,
                };
                send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap())
                    .await;
            } else {
                panic!("unexpected request: {} {}", req.method, req.target);
            }
        }
    });

    let server_url = format!("http://{addr}");
    let output = tokio::task::spawn_blocking(move || {
        Command::new(voxloop_bin())
            .args([
                "ask",
                "Staging's green... ship it?",
                "--wait",
                "--timeout",
                "5s",
                "--json",
                "--server",
                &server_url,
            ])
            .output()
            .unwrap()
    })
    .await
    .unwrap();

    server.await.unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed: WaitResponse =
        serde_json::from_slice(&output.stdout).expect("stdout must be pure JSON");
    assert_eq!(parsed.id, "msg-01JSONHINT");
    assert_eq!(parsed.status, MessageStatus::Replied);
    assert_eq!(parsed.reply.as_deref(), Some("Ship it"));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("voxloop hint: speak first")
            && stderr.contains("contractions")
            && stderr.contains("\"...\"")
            && stderr.contains("--link"),
        "expected post-reply hint on stderr, got: {stderr}"
    );
}

#[tokio::test]
async fn open_sends_valid_http_url_and_rejects_unsafe_schemes_locally() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let req = read_http_request(&mut stream).await.unwrap();
        assert_eq!(req.method, "POST");
        assert_eq!(req.target, "/api/v1/voice/open");
        assert!(
            req.headers
                .to_ascii_lowercase()
                .contains("authorization: bearer open-cli-token"),
            "expected bearer auth header, got: {}",
            req.headers
        );
        let parsed: OpenUrlRequest = serde_json::from_str(&req.body).unwrap();
        assert_eq!(parsed.url, "https://example.com");
        assert_eq!(parsed.device.as_deref(), Some("windows"));
        assert_eq!(parsed.label.as_deref(), Some("Example docs"));
        assert!(
            parsed.from_peer.as_deref().is_some_and(|p| !p.is_empty()),
            "expected auto-detected from_peer"
        );

        let resp = OpenUrlResponse {
            ok: true,
            id: "open-01CLI".to_string(),
            url: parsed.url,
            target_device: "windows-abc123".to_string(),
            delivered_sse: true,
            push_sent: 0,
        };
        send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
    });

    let server_url = format!("http://{addr}");
    let url_clone = server_url.clone();
    let (ok_out, bad_out) = tokio::task::spawn_blocking(move || {
        // 1. Unsafe scheme rejected locally before making any network call
        let bad = Command::new(voxloop_bin())
            .args([
                "open",
                "file:///etc/passwd",
                "--device",
                "windows",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();

        // 2. Valid https URL succeeds and prints clean JSON
        let ok = Command::new(voxloop_bin())
            .args([
                "open",
                "https://example.com",
                "--device",
                "windows",
                "--label",
                "Example docs",
                "--json",
                "--server",
                &url_clone,
                "--token",
                "open-cli-token",
            ])
            .output()
            .unwrap();

        (ok, bad)
    })
    .await
    .unwrap();

    server.await.unwrap();

    assert_eq!(
        bad_out.status.code(),
        Some(1),
        "expected file:// to fail locally with exit 1"
    );
    assert!(
        String::from_utf8_lossy(&bad_out.stderr).contains("http:// or https://"),
        "expected scheme error on stderr, got: {}",
        String::from_utf8_lossy(&bad_out.stderr)
    );

    assert_eq!(
        ok_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&ok_out.stderr)
    );
    let parsed: OpenUrlResponse =
        serde_json::from_slice(&ok_out.stdout).expect("stdout must be valid OpenUrlResponse JSON");
    assert!(parsed.ok);
    assert_eq!(parsed.id, "open-01CLI");
    assert_eq!(parsed.url, "https://example.com");
    assert_eq!(parsed.target_device, "windows-abc123");
    assert!(parsed.delivered_sse);
}

#[tokio::test]
async fn voices_command_requests_agent_filtered_and_prints_preferred_provider() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let req = read_http_request(&mut stream).await.unwrap();
        assert_eq!(req.method, "GET");
        assert_eq!(req.target, "/api/v1/voice/voices?agent_filtered=true");

        let resp = VoicesCatalogResponse {
            voices: vec![VoicePreset {
                id: "en-GB-Chirp3-HD-Charon".to_string(),
                label: "Charon (UK · Chirp 3 HD)".to_string(),
                description: "Chirp 3 HD · Informative, steady British male voice".to_string(),
                accent: "UK".to_string(),
                gender: "male".to_string(),
                tempo: None,
                style_hint: None,
            }],
            default_voice: Some("en-GB-Chirp3-HD-Charon".to_string()),
            intro_voice: None,
            voice_speeds: std::collections::BTreeMap::new(),
            session_voices: std::collections::BTreeMap::new(),
            session_speeds: std::collections::BTreeMap::new(),
            tts_provider: "openai_compat+google_chirp".to_string(),
            preferred_voice_provider: "google_chirp".to_string(),
            active_model: None,
            models: Vec::new(),
            pause_preset: None,
        };
        send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
    });

    let server_url = format!("http://{addr}");
    let output = tokio::task::spawn_blocking(move || {
        Command::new(voxloop_bin())
            .args(["voices", "--server", &server_url])
            .output()
            .unwrap()
    })
    .await
    .unwrap();

    server.await.unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.starts_with("Preferred provider: google_chirp\n"),
        "expected Preferred provider header line, got:\n{stdout}"
    );
    assert!(
        stdout.contains("en-GB-Chirp3-HD-Charon") && stdout.contains("[main]"),
        "expected filtered Chirp voice row, got:\n{stdout}"
    );
}

#[tokio::test]
async fn listen_auto_materializes_attachments_and_attachment_subcommand_downloads() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let download_calls = Arc::new(AtomicUsize::new(0));
    let download_calls_srv = Arc::clone(&download_calls);

    let png_bytes: Arc<Vec<u8>> = Arc::new(vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x10, 8, 6, 0, 0, 0, 0, 0, 0, 0,
    ]);
    let png_bytes_srv = Arc::clone(&png_bytes);

    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let dl_calls = Arc::clone(&download_calls_srv);
            let png = Arc::clone(&png_bytes_srv);
            tokio::spawn(async move {
                let Some(req) = read_http_request(&mut stream).await else {
                    return;
                };
                match (req.method.as_str(), req.target.as_str()) {
                    ("POST", "/api/v1/voice/sessions/register") => {
                        let parsed: RegisterSessionRequest =
                            serde_json::from_str(&req.body).unwrap();
                        let resp = RoutableSession {
                            id: format!("voxloop:{}", parsed.peer),
                            peer: parsed.peer,
                            harness: parsed.harness,
                            host: parsed.host,
                            project: parsed.project,
                            title: parsed.title,
                            nickname: parsed.nickname,
                            source: SessionSource::Voxloop,
                            listening: true,
                            last_seen_at: Utc::now(),
                            last_interaction_at: None,
                            last_voice_id: None,
                            assigned_voice: None,
                            voice_label: None,
                            voice_style_hint: None,
                        };
                        send_json_response(
                            &mut stream,
                            "200 OK",
                            &serde_json::to_string(&resp).unwrap(),
                        )
                        .await;
                    }
                    ("GET", target)
                        if target.starts_with("/api/v1/voice/sessions/agy-shot-1234/wait?") =>
                    {
                        let resp = DispatchWaitResponse {
                            peer: "agy-shot-1234".to_string(),
                            dispatches: vec![InboundDispatch {
                                id: "disp-01SHOT".to_string(),
                                peer: "agy-shot-1234".to_string(),
                                text: "Check this screenshot".to_string(),
                                from_device: Some("desktop-1".to_string()),
                                created_at: Utc::now(),
                                attachments: vec![AttachmentRef {
                                    id: "att-01SHOTPNG".to_string(),
                                    url: "/api/v1/voice/attachments/att-01SHOTPNG".to_string(),
                                    mime: "image/png".to_string(),
                                    width: Some(16),
                                    height: Some(16),
                                    bytes: png.len() as u64,
                                    filename: None,
                                    local_path: None,
                                }],
                            }],
                            timed_out: false,
                            assigned_voice: None,
                            voice_label: None,
                            voice_style_hint: None,
                        };
                        send_json_response(
                            &mut stream,
                            "200 OK",
                            &serde_json::to_string(&resp).unwrap(),
                        )
                        .await;
                    }
                    ("GET", "/api/v1/voice/attachments/att-01SHOTPNG") => {
                        assert!(
                            req.headers
                                .to_ascii_lowercase()
                                .contains("authorization: bearer shot-tok"),
                            "expected bearer auth on attachment download, got: {}",
                            req.headers
                        );
                        dl_calls.fetch_add(1, Ordering::SeqCst);
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            png.len()
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(&png).await;
                        let _ = stream.flush().await;
                    }
                    other => panic!("unexpected request: {other:?}"),
                }
            });
        }
    });

    let xdg_data_1 = std::env::temp_dir().join(format!(
        "voxloop-att-cli-test-1-{}",
        std::process::id()
    ));
    let xdg_data_2 = std::env::temp_dir().join(format!(
        "voxloop-att-cli-test-2-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&xdg_data_1);
    let _ = std::fs::remove_dir_all(&xdg_data_2);

    let server_url = format!("http://{addr}");
    let url_clone = server_url.clone();
    let xdg1_clone = xdg_data_1.clone();
    let xdg2_clone = xdg_data_2.clone();
    let png_expected = Arc::clone(&png_bytes);

    tokio::task::spawn_blocking(move || {
        // 1. voxloop listen --json auto-downloads attachment & populates local_path
        let out_json = Command::new(voxloop_bin())
            .env("XDG_DATA_HOME", &xdg1_clone)
            .args([
                "listen",
                "--peer",
                "agy-shot-1234",
                "--timeout",
                "5s",
                "--json",
                "--server",
                &url_clone,
                "--token",
                "shot-tok",
            ])
            .output()
            .unwrap();
        assert_eq!(
            out_json.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&out_json.stderr)
        );
        let parsed: DispatchWaitResponse = serde_json::from_slice(&out_json.stdout).unwrap();
        assert_eq!(parsed.dispatches.len(), 1);
        assert_eq!(parsed.dispatches[0].attachments.len(), 1);
        let local_path = parsed.dispatches[0].attachments[0]
            .local_path
            .as_deref()
            .expect("expected local_path to be populated");
        assert!(local_path.ends_with("voxloop/attachments/att-01SHOTPNG.png"));
        assert_eq!(std::fs::read(local_path).unwrap(), *png_expected);

        // 2. Second listen in human-readable mode reuses cached file and prints [Attachment: <path>]
        let out_text = Command::new(voxloop_bin())
            .env("XDG_DATA_HOME", &xdg1_clone)
            .args([
                "listen",
                "--peer",
                "agy-shot-1234",
                "--timeout",
                "5s",
                "--server",
                &url_clone,
                "--token",
                "shot-tok",
            ])
            .output()
            .unwrap();
        assert_eq!(out_text.status.code(), Some(0));
        let text_stdout = String::from_utf8_lossy(&out_text.stdout);
        assert!(
            text_stdout.contains(&format!("[Attachment: {local_path}]")),
            "expected [Attachment: <abs_path>] in stdout, got:\n{text_stdout}"
        );

        // 3. voxloop attachment <id> downloads to fresh XDG_DATA_HOME and prints absolute path
        let out_att = Command::new(voxloop_bin())
            .env("XDG_DATA_HOME", &xdg2_clone)
            .args([
                "attachment",
                "att-01SHOTPNG",
                "--server",
                &url_clone,
                "--token",
                "shot-tok",
            ])
            .output()
            .unwrap();
        assert_eq!(
            out_att.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&out_att.stderr)
        );
        let printed_path = String::from_utf8_lossy(&out_att.stdout).trim().to_string();
        assert!(printed_path.ends_with("voxloop/attachments/att-01SHOTPNG.png"));
        assert_eq!(std::fs::read(&printed_path).unwrap(), *png_expected);

        // 4. voxloop attachment <id> --out <custom> saves to custom path and prints absolute path
        let custom_out = xdg2_clone.join("custom").join("saved.png");
        let out_custom = Command::new(voxloop_bin())
            .env("XDG_DATA_HOME", &xdg2_clone)
            .args([
                "attachment",
                "att-01SHOTPNG",
                "--out",
                custom_out.to_str().unwrap(),
                "--server",
                &url_clone,
                "--token",
                "shot-tok",
            ])
            .output()
            .unwrap();
        assert_eq!(out_custom.status.code(), Some(0));
        let printed_custom = String::from_utf8_lossy(&out_custom.stdout).trim().to_string();
        assert!(printed_custom.ends_with("custom/saved.png"));
        assert_eq!(std::fs::read(&printed_custom).unwrap(), *png_expected);
    })
    .await
    .unwrap();

    server.abort();
    // 1 (first listen) + 0 (second listen cached) + 1 (fresh attachment cmd) + 1 (--out custom) = 3
    assert_eq!(download_calls.load(Ordering::SeqCst), 3);

    let _ = std::fs::remove_dir_all(&xdg_data_1);
    let _ = std::fs::remove_dir_all(&xdg_data_2);
}

#[tokio::test]
async fn listen_and_attachment_cmd_preserve_broad_developer_file_extensions() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let apk_bytes = Arc::new(b"PK\x03\x04fake-apk".to_vec());
    let mp4_bytes = Arc::new(b"\x00\x00\x00\x18ftypisom".to_vec());
    let html_bytes = Arc::new(b"<html><body>hi</body></html>".to_vec());
    let pdf_bytes = Arc::new(b"%PDF-1.7\n%%EOF".to_vec());

    let apk_srv = Arc::clone(&apk_bytes);
    let mp4_srv = Arc::clone(&mp4_bytes);
    let html_srv = Arc::clone(&html_bytes);
    let pdf_srv = Arc::clone(&pdf_bytes);

    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let apk = Arc::clone(&apk_srv);
            let mp4 = Arc::clone(&mp4_srv);
            let html = Arc::clone(&html_srv);
            let pdf = Arc::clone(&pdf_srv);
            tokio::spawn(async move {
                let Some(req) = read_http_request(&mut stream).await else {
                    return;
                };
                match (req.method.as_str(), req.target.as_str()) {
                    ("POST", "/api/v1/voice/sessions/register") => {
                        let parsed: RegisterSessionRequest =
                            serde_json::from_str(&req.body).unwrap();
                        let resp = RoutableSession {
                            id: format!("voxloop:{}", parsed.peer),
                            peer: parsed.peer,
                            harness: parsed.harness,
                            host: parsed.host,
                            project: parsed.project,
                            title: parsed.title,
                            nickname: parsed.nickname,
                            source: SessionSource::Voxloop,
                            listening: true,
                            last_seen_at: Utc::now(),
                            last_interaction_at: None,
                            last_voice_id: None,
                            assigned_voice: None,
                            voice_label: None,
                            voice_style_hint: None,
                        };
                        send_json_response(
                            &mut stream,
                            "200 OK",
                            &serde_json::to_string(&resp).unwrap(),
                        )
                        .await;
                    }
                    ("GET", target)
                        if target.starts_with("/api/v1/voice/sessions/agy-files-1234/wait?") =>
                    {
                        let resp = DispatchWaitResponse {
                            peer: "agy-files-1234".to_string(),
                            dispatches: vec![InboundDispatch {
                                id: "disp-01FILES".to_string(),
                                peer: "agy-files-1234".to_string(),
                                text: "Check all files".to_string(),
                                from_device: Some("desktop-1".to_string()),
                                created_at: Utc::now(),
                                attachments: vec![
                                    AttachmentRef {
                                        id: "att-01APK".to_string(),
                                        url: "/api/v1/voice/attachments/att-01APK".to_string(),
                                        mime: "application/vnd.android.package-archive".to_string(),
                                        width: None,
                                        height: None,
                                        bytes: apk.len() as u64,
                                        filename: Some("app-release.apk".to_string()),
                                        local_path: None,
                                    },
                                    AttachmentRef {
                                        id: "att-01MP4".to_string(),
                                        url: "/api/v1/voice/attachments/att-01MP4".to_string(),
                                        mime: "video/mp4".to_string(),
                                        width: None,
                                        height: None,
                                        bytes: mp4.len() as u64,
                                        filename: Some("demo.mp4".to_string()),
                                        local_path: None,
                                    },
                                    AttachmentRef {
                                        id: "att-01HTML".to_string(),
                                        url: "/api/v1/voice/attachments/att-01HTML".to_string(),
                                        mime: "text/html".to_string(),
                                        width: None,
                                        height: None,
                                        bytes: html.len() as u64,
                                        filename: Some("index.html".to_string()),
                                        local_path: None,
                                    },
                                    AttachmentRef {
                                        id: "att-01PDF".to_string(),
                                        url: "/api/v1/voice/attachments/att-01PDF".to_string(),
                                        mime: "application/pdf".to_string(),
                                        width: None,
                                        height: None,
                                        bytes: pdf.len() as u64,
                                        filename: Some("spec.pdf".to_string()),
                                        local_path: None,
                                    },
                                ],
                            }],
                            timed_out: false,
                            assigned_voice: None,
                            voice_label: None,
                            voice_style_hint: None,
                        };
                        send_json_response(
                            &mut stream,
                            "200 OK",
                            &serde_json::to_string(&resp).unwrap(),
                        )
                        .await;
                    }
                    ("GET", "/api/v1/voice/attachments/att-01APK") => {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.android.package-archive\r\nContent-Disposition: attachment; filename=\"app-release.apk\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            apk.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes()).await;
                        let _ = stream.write_all(&apk).await;
                    }
                    ("GET", "/api/v1/voice/attachments/att-01MP4") => {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Disposition: inline; filename=\"demo.mp4\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            mp4.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes()).await;
                        let _ = stream.write_all(&mp4).await;
                    }
                    ("GET", "/api/v1/voice/attachments/att-01HTML") => {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Disposition: attachment; filename=\"index.html\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            html.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes()).await;
                        let _ = stream.write_all(&html).await;
                    }
                    ("GET", "/api/v1/voice/attachments/att-01PDF") => {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/pdf\r\nContent-Disposition: inline; filename=\"spec.pdf\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            pdf.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes()).await;
                        let _ = stream.write_all(&pdf).await;
                    }
                    other => panic!("unexpected request: {other:?}"),
                }
            });
        }
    });

    let xdg_listen = std::env::temp_dir().join(format!(
        "voxloop-broad-att-listen-{}",
        std::process::id()
    ));
    let xdg_fetch = std::env::temp_dir().join(format!(
        "voxloop-broad-att-fetch-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&xdg_listen);
    let _ = std::fs::remove_dir_all(&xdg_fetch);

    let server_url = format!("http://{addr}");
    let url_clone = server_url.clone();
    let xdg_listen_c = xdg_listen.clone();
    let xdg_fetch_c = xdg_fetch.clone();

    tokio::task::spawn_blocking(move || {
        // 1. voxloop listen --json materializes all 4 files with exact sanitized extensions
        let out = Command::new(voxloop_bin())
            .env("XDG_DATA_HOME", &xdg_listen_c)
            .args([
                "listen",
                "--peer",
                "agy-files-1234",
                "--timeout",
                "5s",
                "--json",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let parsed: DispatchWaitResponse = serde_json::from_slice(&out.stdout).unwrap();
        let atts = &parsed.dispatches[0].attachments;
        assert_eq!(atts.len(), 4);
        assert!(atts[0].local_path.as_deref().unwrap().ends_with("att-01APK.apk"));
        assert!(atts[1].local_path.as_deref().unwrap().ends_with("att-01MP4.mp4"));
        assert!(atts[2].local_path.as_deref().unwrap().ends_with("att-01HTML.html"));
        assert!(atts[3].local_path.as_deref().unwrap().ends_with("att-01PDF.pdf"));

        // 2. voxloop attachment <id> on fresh cache uses Content-Disposition filename for HTML/APK
        for (id, suffix) in [
            ("att-01APK", "att-01APK.apk"),
            ("att-01MP4", "att-01MP4.mp4"),
            ("att-01HTML", "att-01HTML.html"),
            ("att-01PDF", "att-01PDF.pdf"),
        ] {
            let dl = Command::new(voxloop_bin())
                .env("XDG_DATA_HOME", &xdg_fetch_c)
                .args(["attachment", id, "--server", &url_clone])
                .output()
                .unwrap();
            assert_eq!(
                dl.status.code(),
                Some(0),
                "stderr: {}",
                String::from_utf8_lossy(&dl.stderr)
            );
            let path = String::from_utf8_lossy(&dl.stdout).trim().to_string();
            assert!(
                path.ends_with(suffix),
                "expected path ending with {suffix}, got {path}"
            );
            assert!(std::path::Path::new(&path).is_file());
        }
    })
    .await
    .unwrap();

    server.abort();
    let _ = std::fs::remove_dir_all(&xdg_listen);
    let _ = std::fs::remove_dir_all(&xdg_fetch);
}

#[tokio::test]
async fn cli_surfaces_assigned_voice_and_persona_hint_only_when_present() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        for _ in 0..6 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            match (req.method.as_str(), req.target.as_str()) {
                ("POST", "/api/v1/voice/sessions/register") => {
                    let parsed: RegisterSessionRequest = serde_json::from_str(&req.body).unwrap();
                    let resp = RoutableSession {
                        id: format!("voxloop:{}", parsed.peer),
                        peer: parsed.peer,
                        harness: parsed.harness,
                        host: parsed.host,
                        project: parsed.project,
                        title: parsed.title,
                        nickname: parsed.nickname,
                        source: SessionSource::Voxloop,
                        listening: true,
                        last_seen_at: Utc::now(),
                        last_interaction_at: None,
                        last_voice_id: None,
                        assigned_voice: Some("pirate_narrator".to_string()),
                        voice_label: Some("Pirate Narrator".to_string()),
                        voice_style_hint: Some(
                            "Speak like a friendly sea captain; keep updates short.".to_string(),
                        ),
                    };
                    send_json_response(
                        &mut stream,
                        "200 OK",
                        &serde_json::to_string(&resp).unwrap(),
                    )
                    .await;
                }
                ("GET", target)
                    if target.starts_with("/api/v1/voice/sessions/agy-persona-1234/wait?") =>
                {
                    let resp = DispatchWaitResponse {
                        peer: "agy-persona-1234".to_string(),
                        dispatches: vec![InboundDispatch {
                            id: "disp-01PERSONA".to_string(),
                            peer: "agy-persona-1234".to_string(),
                            text: "Give me a status update".to_string(),
                            from_device: Some("phone-1".to_string()),
                            created_at: Utc::now(),
                            attachments: Vec::new(),
                        }],
                        timed_out: false,
                        assigned_voice: Some("excited_announcer".to_string()),
                        voice_label: Some("Excited Announcer".to_string()),
                        voice_style_hint: Some(
                            "Deliver updates with upbeat stadium energy.".to_string(),
                        ),
                    };
                    send_json_response(
                        &mut stream,
                        "200 OK",
                        &serde_json::to_string(&resp).unwrap(),
                    )
                    .await;
                }
                ("POST", "/api/v1/voice/messages") => {
                    let parsed: CreateMessageRequest = serde_json::from_str(&req.body).unwrap();
                    let has_persona = parsed.agent_peer == "agy-persona-1234";
                    let mut msg = sample_message(
                        if has_persona {
                            "msg-01PERSONA"
                        } else {
                            "msg-01PLAIN"
                        },
                        parsed.mode,
                        MessageStatus::Waiting,
                        &parsed.spoken_text,
                    );
                    msg.voice_id = if has_persona {
                        "pirate_narrator".to_string()
                    } else {
                        "plain_studio".to_string()
                    };
                    let resp = CreateMessageResponse {
                        message: msg,
                        tts_warning: None,
                        assigned_voice: Some(if has_persona {
                            "pirate_narrator".to_string()
                        } else {
                            "plain_studio".to_string()
                        }),
                        voice_label: Some(if has_persona {
                            "Pirate Narrator".to_string()
                        } else {
                            "Plain Studio".to_string()
                        }),
                        voice_style_hint: has_persona.then(|| {
                            "Speak like a friendly sea captain; keep updates short.".to_string()
                        }),
                    };
                    send_json_response(
                        &mut stream,
                        "200 OK",
                        &serde_json::to_string(&resp).unwrap(),
                    )
                    .await;
                }
                other => panic!("unexpected request: {other:?}"),
            }
        }
    });

    let server_url = format!("http://{addr}");
    let url_clone = server_url.clone();
    tokio::task::spawn_blocking(move || {
        // 1. voxloop listen prints voice in banner + startup persona hint + post-dispatch updated persona hint.
        let listen_out = Command::new(voxloop_bin())
            .args([
                "listen",
                "--peer",
                "agy-persona-1234",
                "--project",
                "demo",
                "--timeout",
                "5s",
                "--json",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        assert_eq!(
            listen_out.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&listen_out.stderr)
        );
        let waited: DispatchWaitResponse = serde_json::from_slice(&listen_out.stdout).unwrap();
        assert_eq!(
            waited.assigned_voice.as_deref(),
            Some("excited_announcer")
        );
        let listen_stderr = String::from_utf8_lossy(&listen_out.stderr);
        assert!(
            listen_stderr.contains(
                "voxloop: listening as agy-persona-1234 (project: demo, voice: pirate_narrator)"
            ),
            "expected assigned voice in listen banner, got:\n{listen_stderr}"
        );
        assert!(
            listen_stderr.contains(
                "voxloop hint: voice persona (Pirate Narrator) — Speak like a friendly sea captain; keep updates short."
            ),
            "expected startup persona hint on stderr, got:\n{listen_stderr}"
        );
        assert!(
            listen_stderr.contains(
                "voxloop hint: voice persona (Excited Announcer) — Deliver updates with upbeat stadium energy."
            ),
            "expected updated post-dispatch persona hint on stderr, got:\n{listen_stderr}"
        );

        // 2. voxloop notify with persona voice prints persona hint to stderr and keeps stdout clean.
        let notify_persona = Command::new(voxloop_bin())
            .args([
                "notify",
                "Ahoy, tests passed.",
                "--peer",
                "agy-persona-1234",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        assert_eq!(notify_persona.status.code(), Some(0));
        assert_eq!(
            String::from_utf8_lossy(&notify_persona.stdout).trim(),
            "msg-01PERSONA"
        );
        let notify_persona_err = String::from_utf8_lossy(&notify_persona.stderr);
        assert!(
            notify_persona_err.contains(
                "voxloop hint: voice persona (Pirate Narrator) — Speak like a friendly sea captain; keep updates short."
            ),
            "expected persona hint on notify stderr, got:\n{notify_persona_err}"
        );

        // 3. voxloop ask with persona voice prints persona hint to stderr and keeps stdout clean JSON.
        let ask_persona = Command::new(voxloop_bin())
            .args([
                "ask",
                "Ahoy, ship it?",
                "--peer",
                "agy-persona-1234",
                "--json",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        assert_eq!(ask_persona.status.code(), Some(0));
        let ask_json: CreateMessageResponse = serde_json::from_slice(&ask_persona.stdout).unwrap();
        assert_eq!(ask_json.assigned_voice.as_deref(), Some("pirate_narrator"));
        let ask_persona_err = String::from_utf8_lossy(&ask_persona.stderr);
        assert!(
            ask_persona_err.contains(
                "voxloop hint: voice persona (Pirate Narrator) — Speak like a friendly sea captain; keep updates short."
            ),
            "expected persona hint on ask stderr, got:\n{ask_persona_err}"
        );

        // 4. Plain voice (no style_hint) produces ZERO persona hint lines on notify and ask.
        let notify_plain = Command::new(voxloop_bin())
            .args([
                "notify",
                "Tests passed cleanly.",
                "--peer",
                "agy-plain-5678",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        assert_eq!(notify_plain.status.code(), Some(0));
        assert!(
            !String::from_utf8_lossy(&notify_plain.stderr).contains("voice persona"),
            "unexpected persona hint for plain voice on notify: {}",
            String::from_utf8_lossy(&notify_plain.stderr)
        );

        let ask_plain = Command::new(voxloop_bin())
            .args([
                "ask",
                "Ready to deploy?",
                "--peer",
                "agy-plain-5678",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        assert_eq!(ask_plain.status.code(), Some(0));
        assert!(
            !String::from_utf8_lossy(&ask_plain.stderr).contains("voice persona"),
            "unexpected persona hint for plain voice on ask: {}",
            String::from_utf8_lossy(&ask_plain.stderr)
        );
    })
    .await
    .unwrap();

    server.await.unwrap();
}

#[tokio::test]
async fn tv_subcommands_dispatch_open_actions_and_filter_tv_devices() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        // 1. voxloop tv open
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert_eq!(req.method, "POST");
            assert_eq!(req.target, "/api/v1/voice/open");
            let parsed: OpenUrlRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.url, "https://example.com/plan");
            assert_eq!(parsed.device.as_deref(), Some("tv"));
            assert_eq!(parsed.label.as_deref(), Some("Plan"));
            let resp = OpenUrlResponse {
                ok: true,
                id: "open-01TV".to_string(),
                url: parsed.url,
                target_device: "tv-living-1".to_string(),
                delivered_sse: true,
                push_sent: 0,
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
        }

        // 2. voxloop tv scroll down --amount 0.75 --device "Living Room"
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert_eq!(req.method, "POST");
            assert_eq!(req.target, "/api/v1/voice/browser/action");
            let parsed: BrowserActionRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.action, "scroll_down");
            assert_eq!(parsed.device.as_deref(), Some("Living Room"));
            assert_eq!(parsed.amount, Some(0.75));
            let resp = BrowserActionResponse {
                ok: true,
                id: "bact-01SCROLL".to_string(),
                action: parsed.action,
                target_device: "tv-living-1".to_string(),
                delivered_sse: true,
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
        }

        // 3. voxloop tv zoom set 125
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert_eq!(req.target, "/api/v1/voice/browser/action");
            let parsed: BrowserActionRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.action, "zoom_set");
            assert_eq!(parsed.device.as_deref(), Some("tv"));
            assert_eq!(parsed.zoom_percent, Some(125));
            let resp = BrowserActionResponse {
                ok: true,
                id: "bact-02ZOOM".to_string(),
                action: parsed.action,
                target_device: "tv-living-1".to_string(),
                delivered_sse: true,
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
        }

        // 4. voxloop tv click "Next"
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert_eq!(req.target, "/api/v1/voice/browser/action");
            let parsed: BrowserActionRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.action, "click");
            assert_eq!(parsed.text.as_deref(), Some("Next"));
            assert_eq!(parsed.selector, None);
            let resp = BrowserActionResponse {
                ok: true,
                id: "bact-03CLICK".to_string(),
                action: parsed.action,
                target_device: "tv-living-1".to_string(),
                delivered_sse: true,
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
        }

        // 5. voxloop tv type "hello world" --submit
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert_eq!(req.target, "/api/v1/voice/browser/action");
            let parsed: BrowserActionRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.action, "input_text");
            assert_eq!(parsed.text.as_deref(), Some("hello world"));
            assert_eq!(parsed.submit, Some(true));
            let resp = BrowserActionResponse {
                ok: true,
                id: "bact-04TYPE".to_string(),
                action: parsed.action,
                target_device: "tv-living-1".to_string(),
                delivered_sse: true,
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
        }

        // 5b. voxloop tv display tv-range
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert_eq!(req.method, "POST");
            assert_eq!(req.target, "/api/v1/voice/browser/action");
            let parsed: BrowserActionRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.action, "display_mode");
            assert_eq!(parsed.device.as_deref(), Some("tv"));
            assert_eq!(parsed.text.as_deref(), Some("tv_range"));
            assert_eq!(parsed.picture, None);
            let resp = BrowserActionResponse {
                ok: true,
                id: "bact-05DISPLAY".to_string(),
                action: parsed.action,
                target_device: "tv-living-1".to_string(),
                delivered_sse: true,
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
        }

        // 5c. voxloop tv display (defaults to cycle)
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert_eq!(req.method, "POST");
            assert_eq!(req.target, "/api/v1/voice/browser/action");
            let parsed: BrowserActionRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.action, "display_mode");
            assert_eq!(parsed.device.as_deref(), Some("tv"));
            assert_eq!(parsed.text.as_deref(), Some("cycle"));
            assert_eq!(parsed.picture, None);
            let resp = BrowserActionResponse {
                ok: true,
                id: "bact-06DISPLAY-CYCLE".to_string(),
                action: parsed.action,
                target_device: "tv-living-1".to_string(),
                delivered_sse: true,
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
        }

        // 5d. voxloop tv display --contrast 0.9 --brightness -15 --warmth -10 (starts from standard -> custom)
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert_eq!(req.method, "POST");
            assert_eq!(req.target, "/api/v1/voice/browser/action");
            let parsed: BrowserActionRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.action, "display_mode");
            assert_eq!(parsed.text.as_deref(), Some("custom"));
            assert_eq!(
                parsed.picture,
                Some(TvPictureSettings {
                    contrast: 0.9,
                    brightness: -15.0,
                    saturation: 1.0,
                    warmth: -10.0,
                    black_level: 0.0,
                    white_level: 255.0,
                })
            );
            let resp = BrowserActionResponse {
                ok: true,
                id: "bact-07DISPLAY-CUSTOM".to_string(),
                action: parsed.action,
                target_device: "tv-living-1".to_string(),
                delivered_sse: true,
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
        }

        // 5e. voxloop tv display soft --warmth 20 --black-level 12 (starts from soft -> custom)
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert_eq!(req.method, "POST");
            assert_eq!(req.target, "/api/v1/voice/browser/action");
            let parsed: BrowserActionRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.action, "display_mode");
            assert_eq!(parsed.text.as_deref(), Some("custom"));
            assert_eq!(
                parsed.picture,
                Some(TvPictureSettings {
                    contrast: 0.88,
                    brightness: 0.0,
                    saturation: 0.92,
                    warmth: 20.0,
                    black_level: 12.0,
                    white_level: 234.0,
                })
            );
            let resp = BrowserActionResponse {
                ok: true,
                id: "bact-08DISPLAY-SOFT-MOD".to_string(),
                action: parsed.action,
                target_device: "tv-living-1".to_string(),
                delivered_sse: true,
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
        }

        // 5f. voxloop tv display soft --warmth 8 (matches soft preset -> keeps "soft")
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert_eq!(req.method, "POST");
            assert_eq!(req.target, "/api/v1/voice/browser/action");
            let parsed: BrowserActionRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.action, "display_mode");
            assert_eq!(parsed.text.as_deref(), Some("soft"));
            assert_eq!(parsed.picture, TvPictureSettings::for_preset("soft"));
            let resp = BrowserActionResponse {
                ok: true,
                id: "bact-09DISPLAY-SOFT-EXACT".to_string(),
                action: parsed.action,
                target_device: "tv-living-1".to_string(),
                delivered_sse: true,
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
        }

        // 6. voxloop tv devices
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert_eq!(req.method, "GET");
            assert_eq!(req.target, "/api/v1/voice/devices");
            let devices = vec![
                DeviceInfo {
                    device_id: "tv-living-1".to_string(),
                    label: "Living Room".to_string(),
                    platform: "tv".to_string(),
                    is_active_speaker: false,
                    dnd_enabled: false,
                    last_seen_at: Utc::now(),
                    online: true,
                    app_version: Some("0.3.27".to_string()),
                    version_code: Some(60),
                },
                DeviceInfo {
                    device_id: "linux-desk-1".to_string(),
                    label: "Office Linux".to_string(),
                    platform: "linux".to_string(),
                    is_active_speaker: true,
                    dnd_enabled: false,
                    last_seen_at: Utc::now(),
                    online: true,
                    app_version: None,
                    version_code: None,
                },
            ];
            send_json_response(
                &mut stream,
                "200 OK",
                &serde_json::to_string(&devices).unwrap(),
            )
            .await;
        }
    });

    let server_url = format!("http://{addr}");
    let url_clone = server_url.clone();
    let results = tokio::task::spawn_blocking(move || {
        // Local validation rejections do not hit the server
        let bad_click = Command::new(voxloop_bin())
            .args(["tv", "click", "--server", &url_clone])
            .output()
            .unwrap();
        let bad_zoom = Command::new(voxloop_bin())
            .args(["tv", "zoom", "set", "400", "--server", &url_clone])
            .output()
            .unwrap();
        let bad_scroll = Command::new(voxloop_bin())
            .args([
                "tv",
                "scroll",
                "down",
                "--amount",
                "9.0",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        let bad_display_contrast = Command::new(voxloop_bin())
            .args([
                "tv",
                "display",
                "--contrast",
                "2.0",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        let bad_display_white = Command::new(voxloop_bin())
            .args([
                "tv",
                "display",
                "--white-level",
                "150",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();

        let open_out = Command::new(voxloop_bin())
            .args([
                "tv",
                "open",
                "https://example.com/plan",
                "--label",
                "Plan",
                "--json",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        let scroll_out = Command::new(voxloop_bin())
            .args([
                "tv",
                "scroll",
                "down",
                "--amount",
                "0.75",
                "--device",
                "Living Room",
                "--json",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        let zoom_out = Command::new(voxloop_bin())
            .args([
                "tv",
                "zoom",
                "set",
                "125",
                "--json",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        let click_out = Command::new(voxloop_bin())
            .args([
                "tv",
                "click",
                "Next",
                "--json",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        let type_out = Command::new(voxloop_bin())
            .args([
                "tv",
                "type",
                "hello world",
                "--submit",
                "--json",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        let display_tv_range_out = Command::new(voxloop_bin())
            .args([
                "tv",
                "display",
                "tv-range",
                "--json",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        let display_default_out = Command::new(voxloop_bin())
            .args(["tv", "display", "--json", "--server", &url_clone])
            .output()
            .unwrap();
        let display_custom_out = Command::new(voxloop_bin())
            .args([
                "tv",
                "display",
                "--contrast",
                "0.9",
                "--brightness",
                "-15",
                "--warmth",
                "-10",
                "--json",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        let display_soft_mod_out = Command::new(voxloop_bin())
            .args([
                "tv",
                "display",
                "soft",
                "--warmth",
                "20",
                "--black-level",
                "12",
                "--json",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        let display_soft_exact_out = Command::new(voxloop_bin())
            .args([
                "tv",
                "display",
                "soft",
                "--warmth",
                "8",
                "--json",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();
        let devices_out = Command::new(voxloop_bin())
            .args(["tv", "devices", "--json", "--server", &url_clone])
            .output()
            .unwrap();

        (
            bad_click,
            bad_zoom,
            bad_scroll,
            bad_display_contrast,
            bad_display_white,
            open_out,
            scroll_out,
            zoom_out,
            click_out,
            type_out,
            display_tv_range_out,
            display_default_out,
            display_custom_out,
            display_soft_mod_out,
            display_soft_exact_out,
            devices_out,
        )
    })
    .await
    .unwrap();

    server.await.unwrap();

    let (
        bad_click,
        bad_zoom,
        bad_scroll,
        bad_display_contrast,
        bad_display_white,
        open_out,
        scroll_out,
        zoom_out,
        click_out,
        type_out,
        display_tv_range_out,
        display_default_out,
        display_custom_out,
        display_soft_mod_out,
        display_soft_exact_out,
        devices_out,
    ) = results;

    assert_eq!(bad_click.status.code(), Some(1));
    assert_eq!(bad_zoom.status.code(), Some(1));
    assert_eq!(bad_scroll.status.code(), Some(1));
    assert_eq!(bad_display_contrast.status.code(), Some(1));
    assert_eq!(bad_display_white.status.code(), Some(1));

    assert_eq!(open_out.status.code(), Some(0));
    let open_json: OpenUrlResponse = serde_json::from_slice(&open_out.stdout).unwrap();
    assert_eq!(open_json.target_device, "tv-living-1");

    assert_eq!(scroll_out.status.code(), Some(0));
    let scroll_json: BrowserActionResponse = serde_json::from_slice(&scroll_out.stdout).unwrap();
    assert_eq!(scroll_json.id, "bact-01SCROLL");

    assert_eq!(zoom_out.status.code(), Some(0));
    let zoom_json: BrowserActionResponse = serde_json::from_slice(&zoom_out.stdout).unwrap();
    assert_eq!(zoom_json.id, "bact-02ZOOM");

    assert_eq!(click_out.status.code(), Some(0));
    let click_json: BrowserActionResponse = serde_json::from_slice(&click_out.stdout).unwrap();
    assert_eq!(click_json.id, "bact-03CLICK");

    assert_eq!(type_out.status.code(), Some(0));
    let type_json: BrowserActionResponse = serde_json::from_slice(&type_out.stdout).unwrap();
    assert_eq!(type_json.id, "bact-04TYPE");

    assert_eq!(display_tv_range_out.status.code(), Some(0));
    let display_tv_range_json: BrowserActionResponse =
        serde_json::from_slice(&display_tv_range_out.stdout).unwrap();
    assert_eq!(display_tv_range_json.id, "bact-05DISPLAY");
    assert_eq!(display_tv_range_json.action, "display_mode");

    assert_eq!(display_default_out.status.code(), Some(0));
    let display_default_json: BrowserActionResponse =
        serde_json::from_slice(&display_default_out.stdout).unwrap();
    assert_eq!(display_default_json.id, "bact-06DISPLAY-CYCLE");
    assert_eq!(display_default_json.action, "display_mode");

    assert_eq!(display_custom_out.status.code(), Some(0));
    let display_custom_json: BrowserActionResponse =
        serde_json::from_slice(&display_custom_out.stdout).unwrap();
    assert_eq!(display_custom_json.id, "bact-07DISPLAY-CUSTOM");
    assert_eq!(display_custom_json.action, "display_mode");

    assert_eq!(display_soft_mod_out.status.code(), Some(0));
    let display_soft_mod_json: BrowserActionResponse =
        serde_json::from_slice(&display_soft_mod_out.stdout).unwrap();
    assert_eq!(display_soft_mod_json.id, "bact-08DISPLAY-SOFT-MOD");
    assert_eq!(display_soft_mod_json.action, "display_mode");

    assert_eq!(display_soft_exact_out.status.code(), Some(0));
    let display_soft_exact_json: BrowserActionResponse =
        serde_json::from_slice(&display_soft_exact_out.stdout).unwrap();
    assert_eq!(display_soft_exact_json.id, "bact-09DISPLAY-SOFT-EXACT");
    assert_eq!(display_soft_exact_json.action, "display_mode");

    assert_eq!(devices_out.status.code(), Some(0));
    let tv_devices: Vec<DeviceInfo> = serde_json::from_slice(&devices_out.stdout).unwrap();
    assert_eq!(tv_devices.len(), 1);
    assert_eq!(tv_devices[0].device_id, "tv-living-1");
    assert_eq!(tv_devices[0].label, "Living Room");
    assert!(tv_devices[0].online);
}

#[tokio::test]
async fn window_subcommands_dispatch_actions_format_table_and_handle_errors() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        // 1. voxloop window list (human-readable table)
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert_eq!(req.method, "POST");
            assert_eq!(req.target, "/api/v1/voice/desktop/window");
            let parsed: WindowActionRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.action, "list");
            assert_eq!(parsed.device.as_deref(), Some("linux"));
            assert_eq!(parsed.query, None);
            let resp = WindowActionResponse {
                ok: true,
                id: "wact-01LIST".to_string(),
                action: "list".to_string(),
                target_device: "linux-desk-1".to_string(),
                delivered_sse: true,
                timed_out: false,
                message: "Listed 2 window(s)".to_string(),
                windows: Some(vec![
                    DesktopWindowInfo {
                        id: "{w-1}".to_string(),
                        title: "Mozilla Firefox".to_string(),
                        app: "firefox".to_string(),
                        active: true,
                        minimized: false,
                        maximized: true,
                    },
                    DesktopWindowInfo {
                        id: "{w-2}".to_string(),
                        title: "Terminal".to_string(),
                        app: "konsole".to_string(),
                        active: false,
                        minimized: true,
                        maximized: false,
                    },
                ]),
                monitors: None,
                attachment_id: None,
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
        }

        // 2. voxloop window focus Visual Studio Code --device Workstation --json
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert_eq!(req.target, "/api/v1/voice/desktop/window");
            let parsed: WindowActionRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.action, "focus");
            assert_eq!(parsed.device.as_deref(), Some("Workstation"));
            assert_eq!(parsed.query.as_deref(), Some("Visual Studio Code"));
            let resp = WindowActionResponse {
                ok: true,
                id: "wact-02FOCUS".to_string(),
                action: "focus".to_string(),
                target_device: "linux-desk-1".to_string(),
                delivered_sse: true,
                timed_out: false,
                message: "Focused Visual Studio Code".to_string(),
                windows: None,
                monitors: None,
                attachment_id: None,
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
        }

        // 3. voxloop window minimize-all (returns ok: false -> non-zero exit)
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            let parsed: WindowActionRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.action, "minimize_all");
            assert_eq!(parsed.device.as_deref(), Some("linux"));
            let resp = WindowActionResponse {
                ok: false,
                id: "wact-03FAIL".to_string(),
                action: "minimize_all".to_string(),
                target_device: "linux-desk-1".to_string(),
                delivered_sse: true,
                timed_out: false,
                message: "Remote window control is disabled in desktop settings".to_string(),
                windows: None,
                monitors: None,
                attachment_id: None,
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
        }

        // 4. voxloop window launch firefox (returns timed_out: true -> exit 4)
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            let parsed: WindowActionRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.action, "launch");
            assert_eq!(parsed.query.as_deref(), Some("firefox"));
            let resp = WindowActionResponse {
                ok: false,
                id: "wact-04TIMEOUT".to_string(),
                action: "launch".to_string(),
                target_device: "linux-desk-1".to_string(),
                delivered_sse: true,
                timed_out: true,
                message: "Desktop did not respond in time".to_string(),
                windows: None,
                monitors: None,
                attachment_id: None,
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
        }

        // 5. voxloop window monitors (human-readable table) and --json
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert_eq!(req.method, "POST");
            assert_eq!(req.target, "/api/v1/voice/desktop/window");
            let parsed: WindowActionRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.action, "list_monitors");
            assert_eq!(parsed.device.as_deref(), Some("linux"));
            assert_eq!(parsed.query, None);
            let resp = WindowActionResponse {
                ok: true,
                id: "wact-05MONS".to_string(),
                action: "list_monitors".to_string(),
                target_device: "linux-desk-1".to_string(),
                delivered_sse: true,
                timed_out: false,
                message: "Listed 2 monitor(s)".to_string(),
                windows: None,
                monitors: Some(vec![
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
                ]),
                attachment_id: None,
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
        }
    });

    let server_url = format!("http://{addr}");
    let url_clone = server_url.clone();
    let results = tokio::task::spawn_blocking(move || {
        // Local validation rejection (whitespace-only query) does not hit server
        let bad_query = Command::new(voxloop_bin())
            .args(["window", "focus", "   ", "--server", &url_clone])
            .output()
            .unwrap();

        let list_out = Command::new(voxloop_bin())
            .args(["window", "list", "--server", &url_clone])
            .output()
            .unwrap();

        let focus_out = Command::new(voxloop_bin())
            .args([
                "window",
                "focus",
                "Visual",
                "Studio",
                "Code",
                "--device",
                "Workstation",
                "--json",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();

        let fail_out = Command::new(voxloop_bin())
            .args(["window", "minimize-all", "--server", &url_clone])
            .output()
            .unwrap();

        let timeout_out = Command::new(voxloop_bin())
            .args(["window", "launch", "firefox", "--json", "--server", &url_clone])
            .output()
            .unwrap();

        let monitors_out = Command::new(voxloop_bin())
            .args(["window", "monitors", "--server", &url_clone])
            .output()
            .unwrap();

        let monitors_json_out = Command::new(voxloop_bin())
            .args(["window", "monitors", "--json", "--server", &url_clone])
            .output()
            .unwrap();

        (
            bad_query,
            list_out,
            focus_out,
            fail_out,
            timeout_out,
            monitors_out,
            monitors_json_out,
        )
    })
    .await
    .unwrap();

    server.await.unwrap();

    let (bad_query, list_out, focus_out, fail_out, timeout_out, monitors_out, monitors_json_out) =
        results;

    assert_eq!(bad_query.status.code(), Some(1));

    assert_eq!(list_out.status.code(), Some(0));
    let list_stdout = String::from_utf8(list_out.stdout).unwrap();
    assert!(list_stdout.contains("STATE"));
    assert!(list_stdout.contains("active,max"));
    assert!(list_stdout.contains("firefox"));
    assert!(list_stdout.contains("Mozilla Firefox"));
    assert!(list_stdout.contains("min"));
    assert!(list_stdout.contains("konsole"));

    assert_eq!(focus_out.status.code(), Some(0));
    let focus_json: WindowActionResponse = serde_json::from_slice(&focus_out.stdout).unwrap();
    assert!(focus_json.ok);
    assert_eq!(focus_json.id, "wact-02FOCUS");

    assert_eq!(fail_out.status.code(), Some(1));
    let fail_stderr = String::from_utf8(fail_out.stderr).unwrap();
    assert!(fail_stderr.contains("Remote window control is disabled"));

    assert_eq!(timeout_out.status.code(), Some(4));
    let timeout_json: WindowActionResponse = serde_json::from_slice(&timeout_out.stdout).unwrap();
    assert!(!timeout_json.ok);
    assert!(timeout_json.timed_out);

    assert_eq!(monitors_out.status.code(), Some(0));
    let mon_stdout = String::from_utf8(monitors_out.stdout).unwrap();
    assert!(mon_stdout.contains("STATE"));
    assert!(mon_stdout.contains("GEOMETRY"));
    assert!(mon_stdout.contains("ORIENTATION"));
    assert!(mon_stdout.contains("SCALE"));
    assert!(mon_stdout.contains("MODEL"));
    assert!(mon_stdout.contains("*      DP-1"));
    assert!(mon_stdout.contains("3840x2160+0+0"));
    assert!(mon_stdout.contains("landscape"));
    assert!(mon_stdout.contains("1.5x"));
    assert!(mon_stdout.contains("Dell U2723QE"));
    assert!(mon_stdout.contains("-      DP-2"));
    assert!(mon_stdout.contains("2160x3840+3840+0"));
    assert!(mon_stdout.contains("portrait"));
    assert!(mon_stdout.contains("1.25x"));
    assert!(mon_stdout.contains("LG 27UP850"));

    assert_eq!(monitors_json_out.status.code(), Some(0));
    let mon_json: WindowActionResponse = serde_json::from_slice(&monitors_json_out.stdout).unwrap();
    assert!(mon_json.ok);
    assert_eq!(mon_json.action, "list_monitors");
    assert_eq!(mon_json.monitors.as_ref().map(Vec::len), Some(2));
}

#[tokio::test]
async fn window_screenshot_dispatches_modes_and_downloads_attachment_locally() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let png_bytes: Arc<Vec<u8>> = Arc::new(vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x04, 8, 6, 0, 0, 0, 0, 0, 0, 0,
    ]);
    let png_srv = Arc::clone(&png_bytes);

    let server = tokio::spawn(async move {
        // 1a. voxloop window screenshot --active (plain stdout -> local file path)
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert_eq!(req.method, "POST");
            assert_eq!(req.target, "/api/v1/voice/desktop/window");
            let parsed: WindowActionRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.action, "screenshot");
            assert_eq!(parsed.query.as_deref(), Some("active"));
            assert_eq!(parsed.wait_ms, Some(12_000));
            let resp = WindowActionResponse {
                ok: true,
                id: "wact-01SHOT".to_string(),
                action: "screenshot".to_string(),
                target_device: "linux-desk-1".to_string(),
                delivered_sse: true,
                timed_out: false,
                message: "Captured active window".to_string(),
                windows: None,
                monitors: None,
                attachment_id: Some("att-01WINSHOT1".to_string()),
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
        }
        // 1b. CLI auto-downloads att-01WINSHOT1
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert_eq!(req.method, "GET");
            assert_eq!(req.target, "/api/v1/voice/attachments/att-01WINSHOT1");
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Disposition: attachment; filename=\"active-shot.png\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                png_srv.len()
            );
            stream.write_all(header.as_bytes()).await.unwrap();
            stream.write_all(&png_srv).await.unwrap();
            stream.flush().await.unwrap();
        }

        // 2a. voxloop window screenshot Firefox --json (JSON output includes local_path)
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            let parsed: WindowActionRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.action, "screenshot");
            assert_eq!(parsed.query.as_deref(), Some("Firefox"));
            assert_eq!(parsed.wait_ms, Some(12_000));
            let resp = WindowActionResponse {
                ok: true,
                id: "wact-02SHOT".to_string(),
                action: "screenshot".to_string(),
                target_device: "linux-desk-1".to_string(),
                delivered_sse: true,
                timed_out: false,
                message: "Captured Firefox window".to_string(),
                windows: None,
                monitors: None,
                attachment_id: Some("att-01WINSHOT2".to_string()),
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
        }
        // 2b. CLI auto-downloads att-01WINSHOT2
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert_eq!(req.method, "GET");
            assert_eq!(req.target, "/api/v1/voice/attachments/att-01WINSHOT2");
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                png_srv.len()
            );
            stream.write_all(header.as_bytes()).await.unwrap();
            stream.write_all(&png_srv).await.unwrap();
            stream.flush().await.unwrap();
        }

        // 3. voxloop window screenshot (default -> query: None), --full -> Some("full"),
        //    --monitor -> Some("monitor"), and targeted --monitor <SELECTOR> variants
        for expected_query in [
            None,
            Some("full"),
            Some("monitor"),
            Some("monitor:DP-2"),
            Some("monitor:portrait"),
            Some("monitor:2160x3840"),
        ] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            let parsed: WindowActionRequest = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed.action, "screenshot");
            assert_eq!(parsed.query.as_deref(), expected_query);
            assert_eq!(parsed.wait_ms, Some(12_000));
            // Reuse already-cached attachment ID so no extra download HTTP call is needed
            let resp = WindowActionResponse {
                ok: true,
                id: "wact-03SHOT".to_string(),
                action: "screenshot".to_string(),
                target_device: "linux-desk-1".to_string(),
                delivered_sse: true,
                timed_out: false,
                message: "Captured".to_string(),
                windows: None,
                monitors: None,
                attachment_id: Some("att-01WINSHOT1".to_string()),
            };
            send_json_response(&mut stream, "200 OK", &serde_json::to_string(&resp).unwrap()).await;
        }
    });

    let xdg_data = std::env::temp_dir().join(format!(
        "voxloop-win-shot-cli-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&xdg_data);

    let server_url = format!("http://{addr}");
    let url_clone = server_url.clone();
    let xdg_clone = xdg_data.clone();
    let results = tokio::task::spawn_blocking(move || {
        let active_out = Command::new(voxloop_bin())
            .env("XDG_DATA_HOME", &xdg_clone)
            .args(["window", "screenshot", "--active", "--server", &url_clone])
            .output()
            .unwrap();

        let query_json_out = Command::new(voxloop_bin())
            .env("XDG_DATA_HOME", &xdg_clone)
            .args([
                "window",
                "screenshot",
                "Firefox",
                "--json",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();

        let default_out = Command::new(voxloop_bin())
            .env("XDG_DATA_HOME", &xdg_clone)
            .args(["window", "screenshot", "--server", &url_clone])
            .output()
            .unwrap();

        let full_out = Command::new(voxloop_bin())
            .env("XDG_DATA_HOME", &xdg_clone)
            .args(["window", "screenshot", "--full", "--server", &url_clone])
            .output()
            .unwrap();

        let monitor_out = Command::new(voxloop_bin())
            .env("XDG_DATA_HOME", &xdg_clone)
            .args(["window", "screenshot", "--monitor", "--server", &url_clone])
            .output()
            .unwrap();

        let monitor_dp2_out = Command::new(voxloop_bin())
            .env("XDG_DATA_HOME", &xdg_clone)
            .args([
                "window",
                "screenshot",
                "--monitor",
                "DP-2",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();

        let monitor_portrait_out = Command::new(voxloop_bin())
            .env("XDG_DATA_HOME", &xdg_clone)
            .args([
                "window",
                "screenshot",
                "--monitor=portrait",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();

        let monitor_geom_out = Command::new(voxloop_bin())
            .env("XDG_DATA_HOME", &xdg_clone)
            .args([
                "window",
                "screenshot",
                "--monitor",
                "2160x3840",
                "--server",
                &url_clone,
            ])
            .output()
            .unwrap();

        (
            active_out,
            query_json_out,
            default_out,
            full_out,
            monitor_out,
            monitor_dp2_out,
            monitor_portrait_out,
            monitor_geom_out,
        )
    })
    .await
    .unwrap();

    server.await.unwrap();

    let (
        active_out,
        query_json_out,
        default_out,
        full_out,
        monitor_out,
        monitor_dp2_out,
        monitor_portrait_out,
        monitor_geom_out,
    ) = results;

    assert_eq!(active_out.status.code(), Some(0));
    let active_path = String::from_utf8(active_out.stdout).unwrap().trim().to_string();
    assert!(active_path.ends_with("att-01WINSHOT1.png"), "unexpected path: {active_path}");
    assert_eq!(std::fs::read(&active_path).unwrap(), *png_bytes);

    assert_eq!(query_json_out.status.code(), Some(0));
    let val: serde_json::Value = serde_json::from_slice(&query_json_out.stdout).unwrap();
    assert_eq!(val["ok"], true);
    assert_eq!(val["action"], "screenshot");
    assert_eq!(val["attachment_id"], "att-01WINSHOT2");
    let json_local_path = val["local_path"].as_str().expect("local_path in --json");
    assert!(json_local_path.ends_with("att-01WINSHOT2.png"));
    assert_eq!(std::fs::read(json_local_path).unwrap(), *png_bytes);

    for out in [
        default_out,
        full_out,
        monitor_out,
        monitor_dp2_out,
        monitor_portrait_out,
        monitor_geom_out,
    ] {
        assert_eq!(out.status.code(), Some(0));
        let p = String::from_utf8(out.stdout).unwrap().trim().to_string();
        assert_eq!(p, active_path);
    }

    let _ = std::fs::remove_dir_all(&xdg_data);
}

#[tokio::test]
async fn notify_and_ask_attach_uploads_multipart_and_errors_on_missing_file() {
    let tmp_dir = std::env::temp_dir().join(format!(
        "voxloop-cli-attach-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    // Minimal valid PNG header + IHDR bytes
    let png_bytes: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x10, 0x08, 0x02, 0x00, 0x00, 0x00,
    ];
    let png_path = tmp_dir.join("preview.png");
    std::fs::write(&png_path, &png_bytes).unwrap();

    let log_bytes = b"build step ok\n".to_vec();
    let log_path = tmp_dir.join("build.log");
    std::fs::write(&log_path, &log_bytes).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let upload_count = Arc::new(AtomicUsize::new(0));
    let upload_count_srv = Arc::clone(&upload_count);
    let png_bytes_srv = png_bytes.clone();
    let log_bytes_srv = log_bytes.clone();

    let server = tokio::spawn(async move {
        // Expect:
        // 1) notify with 2 attachments -> 2 POST /attachments + 1 POST /messages
        // 2) ask with 1 attachment -> 1 POST /attachments + 1 POST /messages
        // 3) notify with missing file -> 0 HTTP requests
        for _ in 0..5 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert!(
                req.headers
                    .to_ascii_lowercase()
                    .contains("authorization: bearer attach-tok"),
                "expected bearer auth header on {} {}, got: {}",
                req.method,
                req.target,
                req.headers
            );

            match (req.method.as_str(), req.target.as_str()) {
                ("POST", "/api/v1/voice/attachments") => {
                    assert!(
                        req.headers
                            .to_ascii_lowercase()
                            .contains("content-type: multipart/form-data; boundary="),
                        "expected multipart content-type, got: {}",
                        req.headers
                    );
                    assert!(
                        req.body.contains("name=\"file\""),
                        "expected multipart field name=\"file\", got: {}",
                        req.body
                    );
                    let idx = upload_count_srv.fetch_add(1, Ordering::SeqCst);
                    let resp = match idx {
                        0 => {
                            assert!(req.body.contains("filename=\"preview.png\""));
                            assert!(req.body.to_ascii_lowercase().contains("image/png"));
                            assert!(
                                req.raw_body
                                    .windows(png_bytes_srv.len())
                                    .any(|w| w == png_bytes_srv.as_slice()),
                                "uploaded multipart body must contain exact PNG bytes"
                            );
                            UploadAttachmentResponse {
                                id: "att-01NOTIFYPNG000000000000".to_string(),
                                url: "/api/v1/voice/attachments/att-01NOTIFYPNG000000000000"
                                    .to_string(),
                                mime: "image/png".to_string(),
                                width: Some(16),
                                height: Some(16),
                                bytes: png_bytes_srv.len() as u64,
                                filename: Some("preview.png".to_string()),
                            }
                        }
                        1 => {
                            assert!(req.body.contains("filename=\"build.log\""));
                            assert!(req.body.to_ascii_lowercase().contains("text/plain"));
                            assert!(
                                req.raw_body
                                    .windows(log_bytes_srv.len())
                                    .any(|w| w == log_bytes_srv.as_slice()),
                                "uploaded multipart body must contain exact log bytes"
                            );
                            UploadAttachmentResponse {
                                id: "att-01NOTIFYLOG000000000000".to_string(),
                                url: "/api/v1/voice/attachments/att-01NOTIFYLOG000000000000"
                                    .to_string(),
                                mime: "text/plain".to_string(),
                                width: None,
                                height: None,
                                bytes: log_bytes_srv.len() as u64,
                                filename: Some("build.log".to_string()),
                            }
                        }
                        2 => {
                            assert!(req.body.contains("filename=\"preview.png\""));
                            UploadAttachmentResponse {
                                id: "att-01ASKPNG000000000000000".to_string(),
                                url: "/api/v1/voice/attachments/att-01ASKPNG000000000000000"
                                    .to_string(),
                                mime: "image/png".to_string(),
                                width: Some(16),
                                height: Some(16),
                                bytes: png_bytes_srv.len() as u64,
                                filename: Some("preview.png".to_string()),
                            }
                        }
                        other => panic!("unexpected extra upload #{other}"),
                    };
                    send_json_response(
                        &mut stream,
                        "201 Created",
                        &serde_json::to_string(&resp).unwrap(),
                    )
                    .await;
                }
                ("POST", "/api/v1/voice/messages") => {
                    let parsed: CreateMessageRequest = serde_json::from_str(&req.body).unwrap();
                    let id = match parsed.mode {
                        MessageMode::Notify => {
                            assert_eq!(parsed.spoken_text, "hello");
                            assert_eq!(
                                parsed.attachment_ids,
                                vec![
                                    "att-01NOTIFYPNG000000000000".to_string(),
                                    "att-01NOTIFYLOG000000000000".to_string(),
                                ]
                            );
                            "msg-01ATTACHNOTIFY"
                        }
                        MessageMode::Ask => {
                            assert_eq!(parsed.spoken_text, "Does this look right?");
                            assert_eq!(
                                parsed.attachment_ids,
                                vec!["att-01ASKPNG000000000000000".to_string()]
                            );
                            "msg-01ATTACHASK"
                        }
                    };
                    let resp = CreateMessageResponse {
                        message: sample_message(
                            id,
                            parsed.mode,
                            MessageStatus::Waiting,
                            &parsed.spoken_text,
                        ),
                        tts_warning: None,
                        assigned_voice: None,
                        voice_label: None,
                        voice_style_hint: None,
                    };
                    send_json_response(
                        &mut stream,
                        "201 Created",
                        &serde_json::to_string(&resp).unwrap(),
                    )
                    .await;
                }
                other => panic!("unexpected request: {other:?}"),
            }
        }
    });

    let server_url = format!("http://{addr}");
    let url_clone = server_url.clone();
    let png_arg = png_path.to_string_lossy().to_string();
    let log_arg = log_path.to_string_lossy().to_string();
    let missing_arg = tmp_dir.join("does-not-exist.png").to_string_lossy().to_string();

    let (notify_out, ask_out, missing_out) = tokio::task::spawn_blocking(move || {
        let notify_out = Command::new(voxloop_bin())
            .args([
                "notify",
                "--attach",
                &png_arg,
                "--attach",
                &log_arg,
                "hello",
                "--server",
                &url_clone,
                "--token",
                "attach-tok",
            ])
            .output()
            .unwrap();

        let ask_out = Command::new(voxloop_bin())
            .args([
                "ask",
                "--attach",
                &png_arg,
                "Does this look right?",
                "--server",
                &url_clone,
                "--token",
                "attach-tok",
            ])
            .output()
            .unwrap();

        let missing_out = Command::new(voxloop_bin())
            .args([
                "notify",
                "--attach",
                &missing_arg,
                "hello",
                "--server",
                &url_clone,
                "--token",
                "attach-tok",
            ])
            .output()
            .unwrap();

        (notify_out, ask_out, missing_out)
    })
    .await
    .unwrap();

    server.await.unwrap();

    assert_eq!(
        notify_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&notify_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&notify_out.stdout).trim(),
        "msg-01ATTACHNOTIFY"
    );

    assert_eq!(
        ask_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&ask_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&ask_out.stdout).trim(),
        "msg-01ATTACHASK"
    );

    assert_eq!(missing_out.status.code(), Some(1));
    let missing_err = String::from_utf8_lossy(&missing_out.stderr);
    assert!(
        missing_err.contains("not found") && missing_err.contains("does-not-exist.png"),
        "expected clear missing-file error on stderr, got: {missing_err}"
    );
    assert_eq!(upload_count.load(Ordering::SeqCst), 3);

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[tokio::test]
async fn listen_stream_emits_flushed_ndjson_lines_for_sse_dispatches() {
    use std::io::{BufRead, BufReader};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        // Expect POST /sessions/register followed by GET /sessions/agy-stream-1/stream
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert!(
                req.headers
                    .to_ascii_lowercase()
                    .contains("authorization: bearer stream-tok"),
                "expected bearer auth header, got: {}",
                req.headers
            );
            match (req.method.as_str(), req.target.as_str()) {
                ("POST", "/api/v1/voice/sessions/register") => {
                    let parsed: RegisterSessionRequest = serde_json::from_str(&req.body).unwrap();
                    assert_eq!(parsed.peer, "agy-stream-1");
                    assert!(parsed.listening);
                    let resp = RoutableSession {
                        id: format!("voxloop:{}", parsed.peer),
                        peer: parsed.peer,
                        harness: parsed.harness,
                        host: parsed.host,
                        project: parsed.project,
                        title: parsed.title,
                        nickname: parsed.nickname,
                        source: SessionSource::Voxloop,
                        listening: true,
                        last_seen_at: Utc::now(),
                        last_interaction_at: None,
                        last_voice_id: None,
                        assigned_voice: Some("af_heart".to_string()),
                        voice_label: Some("Heart".to_string()),
                        voice_style_hint: None,
                    };
                    send_json_response(
                        &mut stream,
                        "200 OK",
                        &serde_json::to_string(&resp).unwrap(),
                    )
                    .await;
                }
                ("GET", "/api/v1/voice/sessions/agy-stream-1/stream") => {
                    let batch1 = DispatchWaitResponse {
                        peer: "agy-stream-1".to_string(),
                        dispatches: vec![InboundDispatch {
                            id: "disp-01STREAM1".to_string(),
                            peer: "agy-stream-1".to_string(),
                            text: "check the build logs".to_string(),
                            from_device: Some("phone-1".to_string()),
                            created_at: Utc::now(),
                            attachments: Vec::new(),
                        }],
                        timed_out: false,
                        assigned_voice: Some("af_heart".to_string()),
                        voice_label: Some("Heart".to_string()),
                        voice_style_hint: None,
                    };
                    let batch2 = DispatchWaitResponse {
                        peer: "agy-stream-1".to_string(),
                        dispatches: vec![InboundDispatch {
                            id: "disp-01STREAM2".to_string(),
                            peer: "agy-stream-1".to_string(),
                            text: "ship the release".to_string(),
                            from_device: Some("desktop-1".to_string()),
                            created_at: Utc::now(),
                            attachments: Vec::new(),
                        }],
                        timed_out: false,
                        assigned_voice: Some("af_heart".to_string()),
                        voice_label: Some("Heart".to_string()),
                        voice_style_hint: None,
                    };

                    let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n: connected\n\n";
                    stream.write_all(headers.as_bytes()).await.unwrap();
                    stream.flush().await.unwrap();

                    let frame1 = format!(
                        "event: dispatch\ndata: {}\n\n",
                        serde_json::to_string(&batch1).unwrap()
                    );
                    stream.write_all(frame1.as_bytes()).await.unwrap();
                    stream.flush().await.unwrap();

                    tokio::time::sleep(std::time::Duration::from_millis(60)).await;

                    let frame2 = format!(
                        "event: dispatch\ndata: {}\n\n",
                        serde_json::to_string(&batch2).unwrap()
                    );
                    stream.write_all(frame2.as_bytes()).await.unwrap();
                    stream.flush().await.unwrap();

                    // Hold the SSE connection open until the test drops the client
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                }
                other => panic!("unexpected request: {other:?}"),
            }
        }
    });

    let server_url = format!("http://{addr}");
    let (line1, line2, exit_code) = tokio::task::spawn_blocking(move || {
        let mut child = Command::new(voxloop_bin())
            .args([
                "listen",
                "--stream",
                "--peer",
                "agy-stream-1",
                "--server",
                &server_url,
                "--token",
                "stream-tok",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();

        let stdout = child.stdout.take().unwrap();
        let mut reader = BufReader::new(stdout);
        let mut line1 = String::new();
        let mut line2 = String::new();
        reader.read_line(&mut line1).unwrap();
        reader.read_line(&mut line2).unwrap();

        // Terminate cleanly via SIGTERM on Unix (or kill fallback)
        #[cfg(unix)]
        {
            let _ = Command::new("kill")
                .args(["-TERM", &child.id().to_string()])
                .status();
        }
        #[cfg(not(unix))]
        {
            let _ = child.kill();
        }

        let status = child.wait().unwrap();
        (line1, line2, status.code())
    })
    .await
    .unwrap();

    server.abort();

    #[cfg(unix)]
    assert_eq!(exit_code, Some(0), "expected clean exit 0 on SIGTERM");

    // Verify each line is compact single-line NDJSON with exact fields and zero extra noise
    assert!(line1.ends_with('\n'));
    assert!(line2.ends_with('\n'));
    let v1: Value = serde_json::from_str(line1.trim()).expect("line 1 valid JSON");
    let v2: Value = serde_json::from_str(line2.trim()).expect("line 2 valid JSON");

    assert_eq!(v1["type"], "dispatch");
    assert_eq!(v1["peer"], "agy-stream-1");
    assert_eq!(v1["id"], "disp-01STREAM1");
    assert_eq!(v1["text"], "check the build logs");
    assert_eq!(v1["from_device"], "phone-1");
    assert!(v1["created_at"].is_string());
    assert!(v1.get("attachments").is_none(), "empty attachments should be omitted");
    assert_eq!(v1["assigned_voice"], "af_heart");
    assert_eq!(v1["voice_label"], "Heart");

    assert_eq!(v2["type"], "dispatch");
    assert_eq!(v2["peer"], "agy-stream-1");
    assert_eq!(v2["id"], "disp-01STREAM2");
    assert_eq!(v2["text"], "ship the release");
    assert_eq!(v2["from_device"], "desktop-1");
    assert!(v2["created_at"].is_string());
    assert!(v2.get("attachments").is_none(), "empty attachments should be omitted");
    assert_eq!(v2["assigned_voice"], "af_heart");
    assert_eq!(v2["voice_label"], "Heart");
}

#[tokio::test]
async fn notify_listen_sends_message_then_waits_and_prints_pure_json() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let sequence = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sequence_srv = Arc::clone(&sequence);

    let server = tokio::spawn(async move {
        // Expect: 1) POST /messages, 2) POST /sessions/register, 3) GET /sessions/{peer}/wait
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            assert!(
                req.headers
                    .to_ascii_lowercase()
                    .contains("authorization: bearer nl-tok"),
                "expected bearer auth header, got: {}",
                req.headers
            );
            sequence_srv
                .lock()
                .unwrap()
                .push(format!("{} {}", req.method, req.target));

            match (req.method.as_str(), req.target.as_str()) {
                ("POST", "/api/v1/voice/messages") => {
                    let parsed: CreateMessageRequest = serde_json::from_str(&req.body).unwrap();
                    assert_eq!(parsed.mode, MessageMode::Notify);
                    assert_eq!(parsed.spoken_text, "Done!");
                    assert_eq!(parsed.agent_peer, "agy-nl-1");
                    let resp = CreateMessageResponse {
                        message: sample_message(
                            "msg-01NOTIFYLISTEN",
                            MessageMode::Notify,
                            MessageStatus::Waiting,
                            &parsed.spoken_text,
                        ),
                        tts_warning: None,
                        assigned_voice: Some("af_heart".to_string()),
                        voice_label: Some("Heart".to_string()),
                        voice_style_hint: None,
                    };
                    send_json_response(
                        &mut stream,
                        "201 Created",
                        &serde_json::to_string(&resp).unwrap(),
                    )
                    .await;
                }
                ("POST", "/api/v1/voice/sessions/register") => {
                    let parsed: RegisterSessionRequest = serde_json::from_str(&req.body).unwrap();
                    assert_eq!(parsed.peer, "agy-nl-1");
                    assert!(parsed.listening);
                    let resp = RoutableSession {
                        id: format!("voxloop:{}", parsed.peer),
                        peer: parsed.peer,
                        harness: parsed.harness,
                        host: parsed.host,
                        project: parsed.project,
                        title: parsed.title,
                        nickname: parsed.nickname,
                        source: SessionSource::Voxloop,
                        listening: true,
                        last_seen_at: Utc::now(),
                        last_interaction_at: None,
                        last_voice_id: None,
                        assigned_voice: Some("af_heart".to_string()),
                        voice_label: Some("Heart".to_string()),
                        voice_style_hint: None,
                    };
                    send_json_response(
                        &mut stream,
                        "200 OK",
                        &serde_json::to_string(&resp).unwrap(),
                    )
                    .await;
                }
                ("GET", target)
                    if target.starts_with("/api/v1/voice/sessions/agy-nl-1/wait?timeout=") =>
                {
                    let resp = DispatchWaitResponse {
                        peer: "agy-nl-1".to_string(),
                        dispatches: vec![InboundDispatch {
                            id: "disp-01NL1".to_string(),
                            peer: "agy-nl-1".to_string(),
                            text: "now deploy to staging".to_string(),
                            from_device: Some("phone-1".to_string()),
                            created_at: Utc::now(),
                            attachments: Vec::new(),
                        }],
                        timed_out: false,
                        assigned_voice: Some("af_heart".to_string()),
                        voice_label: Some("Heart".to_string()),
                        voice_style_hint: None,
                    };
                    send_json_response(
                        &mut stream,
                        "200 OK",
                        &serde_json::to_string(&resp).unwrap(),
                    )
                    .await;
                }
                other => panic!("unexpected request: {other:?}"),
            }
        }
    });

    let server_url = format!("http://{addr}");
    let output = tokio::task::spawn_blocking(move || {
        Command::new(voxloop_bin())
            .args([
                "notify",
                "--listen",
                "--listen-timeout",
                "5s",
                "--peer",
                "agy-nl-1",
                "--server",
                &server_url,
                "--token",
                "nl-tok",
                "Done!",
            ])
            .output()
            .unwrap()
    })
    .await
    .unwrap();

    server.await.unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let seq = sequence.lock().unwrap();
    assert_eq!(seq.len(), 3);
    assert_eq!(seq[0], "POST /api/v1/voice/messages");
    assert_eq!(seq[1], "POST /api/v1/voice/sessions/register");
    assert!(seq[2].starts_with("GET /api/v1/voice/sessions/agy-nl-1/wait?timeout="));

    // Stdout must be 100% pure DispatchWaitResponse JSON (no msg-id line before it)
    let parsed: DispatchWaitResponse = serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout was not pure DispatchWaitResponse JSON ({e}): {}",
            String::from_utf8_lossy(&output.stdout)
        )
    });
    assert_eq!(parsed.peer, "agy-nl-1");
    assert!(!parsed.timed_out);
    assert_eq!(parsed.dispatches.len(), 1);
    assert_eq!(parsed.dispatches[0].text, "now deploy to staging");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("voxloop: sent msg-01NOTIFYLISTEN; listening as agy-nl-1"),
        "expected status line on stderr, got: {stderr}"
    );
}
